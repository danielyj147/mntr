use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::disk::{Access, FileDevice};
use ntfs::mft::{AttributeType, well_known};

use crate::apple::AppleMount;
use crate::paths::path_of;

const SAMPLE: usize = 6;

pub fn run(image: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let mut samples = Vec::new();
    for number in well_known::FIRST_USER..volume.record_count() {
        let Ok(inode) = volume.inode(number) else { continue };
        if !inode.base.in_use() || inode.base.is_extension() {
            continue;
        }
        let named: Vec<Vec<u16>> = inode.attributes()?.iter().filter(|a| a.kind() == AttributeType::DATA && a.name_length() > 0).map(|a| a.name_units()).collect();
        if named.is_empty() {
            continue;
        }
        let Some(path) = path_of(&volume, number)? else { continue };
        let mut contents = Vec::new();
        for name in &named {
            contents.push((String::from_utf16_lossy(name), volume.read_stream(&inode, AttributeType::DATA, name)?));
        }
        samples.push((number, inode.is_directory(), path, contents));
        if samples.len() == SAMPLE {
            break;
        }
    }
    let mount = AppleMount::read_only(&image)?;
    for (number, directory, path, streams) in &samples {
        let full = mount.path(path);
        let listed = Command::new("xattr").arg(&full).output()?;
        let names: Vec<String> = String::from_utf8_lossy(&listed.stdout).lines().map(str::to_string).collect();
        println!("record {number} ({}) streams {:?}", if *directory { "directory" } else { "file" }, streams.iter().map(|(n, c)| format!("{n} [{} bytes]", c.len())).collect::<Vec<_>>());
        println!("  apple xattrs {names:?}");
        for (name, content) in streams {
            let value = Command::new("xattr").args(["-px", name]).arg(&full).output()?;
            let hex: String = String::from_utf8_lossy(&value.stdout).split_whitespace().collect();
            let expected: String = content.iter().map(|b| format!("{b:02X}")).collect();
            println!(
                "  xattr {name}: {}",
                if !value.status.success() {
                    "absent".to_string()
                } else if hex == expected {
                    "same bytes as stream".to_string()
                } else {
                    format!("differs ({} hex chars vs {})", hex.len(), expected.len())
                }
            );
        }
    }
    Ok(true)
}

pub fn probe_finder_info(fixture: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    use mntr_fs::{Filesystem, Kind, Mode, XattrPolicy};
    let image = PathBuf::from("target/scratch/probe-finder-info.img");
    let _ = std::fs::remove_file(&image);
    Command::new("cp").arg("-c").arg(&fixture).arg(&image).status()?;
    let finder_info: Vec<u8> = (1..=32).collect();
    let mut afp_info = vec![0u8; 60];
    afp_info[0..4].copy_from_slice(b"AFP\0");
    afp_info[4..8].copy_from_slice(&[0, 0, 1, 0]);
    afp_info[12..16].copy_from_slice(&[0x80, 0, 0, 0]);
    afp_info[16..48].copy_from_slice(&finder_info);
    let fork = b"resource fork bytes".to_vec();
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::WriteImage)?), Mode::ReadWrite)?;
    let root = fs.root()?;
    let file = fs.create(root, "afp.bin", Kind::File)?;
    fs.set_xattr(file.id, "AFP_AfpInfo", &afp_info, XattrPolicy::Either)?;
    fs.set_xattr(file.id, "AFP_Resource", &fork, XattrPolicy::Either)?;
    fs.unmount()?;
    let mount = AppleMount::read_only(&image)?;
    let path = mount.path("afp.bin");
    let names = Command::new("xattr").arg(&path).output()?;
    println!("apple xattr names {:?}", String::from_utf8_lossy(&names.stdout).lines().collect::<Vec<_>>());
    for (name, expected) in [("com.apple.FinderInfo", &finder_info), ("com.apple.ResourceFork", &fork), ("AFP_AfpInfo", &afp_info)] {
        let value = Command::new("xattr").args(["-px", name]).arg(&path).output()?;
        let hex: String = String::from_utf8_lossy(&value.stdout).split_whitespace().collect();
        let wanted: String = expected.iter().map(|b| format!("{b:02X}")).collect();
        println!(
            "  {name}: {}",
            if !value.status.success() {
                format!("absent ({})", String::from_utf8_lossy(&value.stderr).trim())
            } else if hex == wanted {
                "matches".into()
            } else {
                format!("differs: {hex}")
            }
        );
    }
    Ok(true)
}
