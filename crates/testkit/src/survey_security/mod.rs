use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::directory::Namespace;
use ntfs::disk::{Access, FileDevice};

pub fn run(image: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let mut stats: HashMap<&'static str, u64> = HashMap::new();
    let mut attributes: HashMap<(bool, u32), u64> = HashMap::new();
    let mut ids: HashMap<(bool, u32), u64> = HashMap::new();
    for number in 24..volume.record_count() {
        let Ok(directory) = volume.inode(number) else { continue };
        if !directory.is_directory() {
            continue;
        }
        let Some(parent_id) = directory.standard_information()?.security_id else { continue };
        let mut children: Vec<(bool, u32)> = Vec::new();
        for entry in volume.list(&directory)? {
            if entry.file_name.namespace == Namespace::Dos || entry.reference.record() < 24 {
                continue;
            }
            let Ok(child) = volume.inode_by_reference(entry.reference) else { continue };
            let si = child.standard_information()?;
            let Some(id) = si.security_id else { continue };
            children.push((child.is_directory(), id));
            *attributes.entry((child.is_directory(), si.attributes)).or_default() += 1;
            *ids.entry((child.is_directory(), id)).or_default() += 1;
        }
        for &(is_dir, id) in &children {
            let key = match (is_dir, id == parent_id) {
                (false, true) => "file id equals parent directory id",
                (false, false) => "file id differs from parent directory id",
                (true, true) => "subdirectory id equals parent directory id",
                (true, false) => "subdirectory id differs from parent directory id",
            };
            *stats.entry(key).or_default() += 1;
            let siblings_same_kind: Vec<u32> = children.iter().filter(|c| c.0 == is_dir).map(|c| c.1).collect();
            let mut counts: HashMap<u32, usize> = HashMap::new();
            for s in &siblings_same_kind {
                *counts.entry(*s).or_default() += 1;
            }
            let mode = counts.iter().max_by_key(|(_, c)| **c).map(|(id, _)| *id).unwrap();
            *stats.entry(if id == mode { "id equals most common sibling id of same kind" } else { "id differs from most common sibling id" }).or_default() += 1;
        }
    }
    let mut lines: Vec<_> = stats.into_iter().collect();
    lines.sort();
    for (k, v) in lines {
        println!("{v:>8}  {k}");
    }
    let mut attrs: Vec<_> = attributes.into_iter().collect();
    attrs.sort_by_key(|e| std::cmp::Reverse(e.1));
    for ((is_dir, value), count) in attrs.into_iter().take(8) {
        println!("{count:>8}  {} $SI attributes {value:#x}", if is_dir { "directory" } else { "file" });
    }
    let mut ids: Vec<_> = ids.into_iter().collect();
    ids.sort_by_key(|e| std::cmp::Reverse(e.1));
    for ((is_dir, id), count) in ids.into_iter().take(8) {
        println!("{count:>8}  {} security id {id:#x}", if is_dir { "directory" } else { "file" });
    }
    Ok(true)
}
