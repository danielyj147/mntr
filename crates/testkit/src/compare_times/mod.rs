use std::path::PathBuf;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use mntr_fs::{Filesystem, Mode};
use ntfs::disk::{Access, FileDevice};

pub fn run(image: PathBuf, mount_root: PathBuf, folder: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::ReadOnly)?), Mode::ReadOnly)?;
    let mut directory = fs.root()?;
    for component in folder.strip_prefix(&mount_root)?.components() {
        directory = fs.lookup(directory, &component.as_os_str().to_string_lossy())?.id;
    }
    let (entries, _) = fs.read_directory_after(directory, None, usize::MAX)?;
    let (mut same, mut different, mut missing, mut largest_gap) = (0usize, 0usize, 0usize, 0i128);
    for entry in entries.iter().filter(|e| !e.name.starts_with("._")) {
        let then = fs.attributes(entry.id)?.modified.unix_nanos();
        let Ok(now) = std::fs::symlink_metadata(folder.join(&entry.name)).and_then(|m| m.modified()) else {
            missing += 1;
            continue;
        };
        let now = now.duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as i128).unwrap_or(0);
        match now == then {
            true => same += 1,
            false => {
                different += 1;
                largest_gap = largest_gap.max((now - then).abs());
            }
        }
    }
    println!("modified times vs the clone: {same} identical, {different} different (largest gap {largest_gap} ns), {missing} not found on the mount");
    Ok(different == 0 && missing == 0)
}
