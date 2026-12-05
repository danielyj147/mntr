use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use mntr_fs::{Filesystem, Mode};
use ntfs::Volume;
use ntfs::disk::{Access, FileDevice};
use ntfs::mft::AttributeType;

const RECORD_NUMBER: u64 = 0x0000_FFFF_FFFF_FFFF;

pub fn run(device: PathBuf, mount_root: PathBuf, folder: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let volume = Volume::open(Arc::new(FileDevice::open(&device, Access::ReadOnly)?))?;
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&device, Access::ReadOnly)?), Mode::ReadOnly)?;
    let mut directory = fs.root()?;
    for component in folder.strip_prefix(&mount_root)?.components() {
        directory = fs.lookup(directory, &component.as_os_str().to_string_lossy())?.id;
    }
    let (entries, _) = fs.read_directory_after(directory, None, usize::MAX)?;
    let mut streams: BTreeMap<String, (usize, usize, u64)> = BTreeMap::new();
    let (mut with_list, mut files) = (0, 0);
    for entry in &entries {
        files += 1;
        let inode = volume.inode(entry.id.0 & RECORD_NUMBER)?;
        with_list += usize::from(!inode.extensions.is_empty());
        for attribute in inode.attributes()? {
            if attribute.kind() != AttributeType::DATA || attribute.name_length() == 0 {
                continue;
            }
            let name = String::from_utf16_lossy(&attribute.name_units());
            let slot = streams.entry(name).or_default();
            match attribute.non_resident() {
                Ok(nr) => {
                    slot.1 += 1;
                    slot.2 += nr.data_size;
                }
                Err(_) => slot.0 += 1,
            }
        }
    }
    println!("{files} entries, {with_list} with extension records");
    for (name, (resident, outside, bytes)) in &streams {
        println!("stream {name:<45} resident {resident:>5}  non-resident {outside:>5} ({} KiB)", bytes / 1024);
    }
    Ok(true)
}
