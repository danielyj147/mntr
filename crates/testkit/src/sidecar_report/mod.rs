use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use mntr_fs::{Filesystem, Mode};
use mntr_nfs::sidecars::Sidecars;
use ntfs::disk::{Access, FileDevice};

const PROVENANCE: &str = "com.apple.provenance";

pub fn run(device: PathBuf, mount_root: PathBuf, folder: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&device, Access::ReadOnly)?), Mode::ReadOnly)?;
    let mut directory = fs.root()?;
    for component in folder.strip_prefix(&mount_root)?.components() {
        directory = fs.lookup(directory, &component.as_os_str().to_string_lossy())?.id;
    }
    let sidecars = Sidecars::default();
    let mut tally: BTreeMap<String, usize> = BTreeMap::new();
    let (entries, _) = fs.read_directory_after(directory, None, usize::MAX)?;
    for entry in entries.iter().filter(|e| !e.name.starts_with("._")) {
        let listed = fs.xattr_names(entry.id).map(|names| names.iter().any(|n| n == PROVENANCE));
        let direct = fs.xattr(entry.id, PROVENANCE).map(|v| v.len());
        let content = sidecars.content(&fs, entry.id).map(|c| c.map(|c| c.len()));
        let looked_up = fs.lookup(directory, &entry.name).map(|found| found.id == entry.id);
        let key = format!("listed {listed:?} | direct {direct:?} | sidecar {content:?} | lookup finds same item {looked_up:?}");
        *tally.entry(key).or_default() += 1;
    }
    for (key, count) in &tally {
        println!("{count:>5}  {key}");
    }
    Ok(true)
}
