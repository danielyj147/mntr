use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use mntr_fs::{Filesystem, ItemId, Kind, Mode};
use mntr_nfs::appledouble;
use ntfs::Volume;
use ntfs::disk::{Access, FileDevice};
use ntfs::mft::AttributeType;

const SKIPPED: [&str; 3] = ["System Volume Information", "$RECYCLE.BIN", ".Trashes"];

fn read_all(fs: &Filesystem, id: ItemId) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let size = fs.attributes(id)?.size as usize;
    let mut bytes = vec![0u8; size];
    let mut at = 0;
    while at < size {
        let got = fs.read(id, at as u64, &mut bytes[at..])?;
        if got == 0 {
            break;
        }
        at += got;
    }
    bytes.truncate(at);
    Ok(bytes)
}

fn layout(volume: &Volume, id: ItemId) -> String {
    let Ok(inode) = volume.inode(id.0 & 0xFFFF_FFFF_FFFF) else { return "unreadable".into() };
    let mut parts = vec![format!("{} extension record(s)", inode.extensions.len())];
    for record in std::iter::once(&inode.base).chain(&inode.extensions) {
        for attribute in record.attributes().flatten() {
            let kind = attribute.kind();
            let name = if kind == AttributeType::DATA { String::from_utf16_lossy(&attribute.name_units()) } else { String::new() };
            parts.push(format!("{}{}{}", kind.label(), if name.is_empty() { String::new() } else { format!(":{name}") }, if attribute.is_resident() { "" } else { "(nr)" }));
        }
    }
    parts.join(" ")
}

fn visit(fs: &Filesystem, volume: &Volume, directory: ItemId, kinds: &mut BTreeMap<String, usize>, examples: &mut usize) -> Result<(), Box<dyn std::error::Error>> {
    let (entries, _) = fs.read_directory_after(directory, None, usize::MAX)?;
    for entry in &entries {
        if entry.kind == Kind::Directory {
            if !SKIPPED.contains(&entry.name.as_str()) {
                visit(fs, volume, entry.id, kinds, examples)?;
            }
            continue;
        }
        let Some(sibling_name) = entry.name.strip_prefix("._") else { continue };
        let Ok(sibling) = fs.lookup(directory, sibling_name) else { continue };
        let Ok(contents) = appledouble::decode_complete(&read_all(fs, entry.id)?) else {
            *kinds.entry("not fully understood".into()).or_default() += 1;
            continue;
        };
        let mut wanted = contents.attributes;
        if let Some(info) = contents.finder_info {
            wanted.push(("com.apple.FinderInfo".into(), info.to_vec()));
        }
        if let Some(fork) = contents.resource_fork {
            wanted.push(("com.apple.ResourceFork".into(), fork));
        }
        let mut problems = Vec::new();
        for (name, value) in &wanted {
            let generic = if name.starts_with("com.apple.") { name.clone() } else { "(other attribute)".into() };
            match fs.xattr(sibling.id, name) {
                Ok(got) if &got == value => {}
                Ok(got) => problems.push(format!(
                    "{generic}: value differs ({} bytes in '._', {} read back, first difference at byte {})",
                    value.len(),
                    got.len(),
                    value.iter().zip(&got).position(|(a, b)| a != b).unwrap_or(value.len().min(got.len()))
                )),
                Err(e) => problems.push(format!("{generic}: {}", e.to_string().split(':').next().unwrap_or_default())),
            }
        }
        let shape = format!("{:?} links={}", sibling.kind, sibling.links);
        if !problems.is_empty() && *examples < 6 {
            *examples += 1;
            println!("example: record {} | {}", sibling.id.0 & 0xFFFF_FFFF_FFFF, layout(volume, sibling.id));
        }
        let key = if problems.is_empty() { "all attributes read back equal".into() } else { format!("{shape}: {}", problems.join(" | ")) };
        *kinds.entry(key).or_default() += 1;
    }
    Ok(())
}

fn find(fs: &Filesystem, wanted: &[u64]) -> Result<Vec<ItemId>, Box<dyn std::error::Error>> {
    let mut pending = vec![fs.root()?];
    let mut found = Vec::new();
    while let Some(directory) = pending.pop() {
        let (entries, _) = fs.read_directory_after(directory, None, usize::MAX)?;
        for entry in &entries {
            if entry.kind == Kind::Directory && !SKIPPED.contains(&entry.name.as_str()) {
                pending.push(entry.id);
            }
            if wanted.contains(&(entry.id.0 & 0xFFFF_FFFF_FFFF)) {
                found.push(entry.id);
            }
        }
    }
    Ok(found)
}

pub fn reproduce(image: PathBuf, records: &[u64]) -> Result<bool, Box<dyn std::error::Error>> {
    let value = b"\x01\x02\x00\x00\x00\x00\x00\x00\x00\x00\x00";
    let ids = {
        let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::WriteImage)?), Mode::ReadWrite)?;
        let ids = find(&fs, records)?;
        for &id in &ids {
            let set = fs.set_xattr(id, "com.apple.provenance", value, mntr_fs::XattrPolicy::CreateOnly);
            let back = fs.xattr(id, "com.apple.provenance").map(|v| v == value);
            println!("record {}: set {:?}, read back in session {:?}", id.0 & 0xFFFF_FFFF_FFFF, set.map(|_| "ok"), back);
        }
        fs.unmount()?;
        ids
    };
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::ReadOnly)?), Mode::ReadOnly)?;
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    for id in ids {
        println!("record {}: after remount {:?} | {}", id.0 & 0xFFFF_FFFF_FFFF, fs.xattr(id, "com.apple.provenance").map(|v| v == value), layout(&volume, id));
    }
    Ok(true)
}

pub fn run(device: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&device, Access::ReadOnly)?), Mode::ReadOnly)?;
    let volume = Volume::open(Arc::new(FileDevice::open(&device, Access::ReadOnly)?))?;
    let mut kinds = BTreeMap::new();
    let mut examples = 0;
    visit(&fs, &volume, fs.root()?, &mut kinds, &mut examples)?;
    for (kind, count) in &kinds {
        println!("{count:7}  {kind}");
    }
    Ok(true)
}
