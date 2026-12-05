use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ntfs::Volume;
use ntfs::directory::Namespace;
use ntfs::disk::{Access, FileDevice};

pub fn run(image: PathBuf, source: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let started = Instant::now();
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let mut failures = 0usize;
    let mut bytes = 0u64;
    let expected = compare_directory(&volume, &volume.root()?, &source, &mut failures, &mut bytes)?;
    println!("compared {expected} files, {bytes} bytes, {failures} failures in {:.2}s", started.elapsed().as_secs_f64());
    Ok(failures == 0)
}

fn compare_directory(volume: &Volume, directory: &ntfs::volume::Inode, source: &Path, failures: &mut usize, bytes: &mut u64) -> Result<usize, Box<dyn std::error::Error>> {
    let listed: BTreeSet<String> = volume.list(directory)?.into_iter().filter(|e| e.file_name.namespace != Namespace::Dos && e.reference.record() >= 16).map(|e| e.file_name.name_string()).collect();
    let mut on_disk = BTreeSet::new();
    let mut compared = 0;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        on_disk.insert(name.clone());
        let child = match volume.lookup(directory, &name).and_then(|r| volume.inode_by_reference(r)) {
            Ok(child) => child,
            Err(e) => {
                *failures += 1;
                println!("lookup failed for entry {compared}: {e}");
                continue;
            }
        };
        if entry.file_type()?.is_dir() {
            compared += compare_directory(volume, &child, &entry.path(), failures, bytes)?;
            continue;
        }
        let expected = fs::read(entry.path())?;
        let mut actual = vec![0u8; expected.len() + 1];
        let read = volume.read_data(&child, &[], 0, &mut actual)?;
        actual.truncate(read);
        if actual != expected {
            *failures += 1;
            println!("content mismatch in record {}: {} bytes expected, {} read", child.number(), expected.len(), read);
        }
        *bytes += read as u64;
        compared += 1;
    }
    let missing: Vec<_> = on_disk.difference(&listed).collect();
    let extra: Vec<_> = listed.difference(&on_disk).collect();
    if !missing.is_empty() || !extra.is_empty() {
        *failures += 1;
        println!("listing differs: {} missing from index, {} unexpected", missing.len(), extra.len());
    }
    Ok(compared)
}
