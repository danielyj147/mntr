use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::check::check;
use ntfs::disk::{Access, FileDevice};
use ntfs::files::Kind;

pub fn run(source: PathBuf, target: PathBuf, files: usize) -> Result<bool, Box<dyn std::error::Error>> {
    let _ = std::fs::remove_file(&target);
    Command::new("cp").arg("-c").arg(&source).arg(&target).status()?;
    let volume = Volume::open(Arc::new(FileDevice::open(&target, Access::WriteImage)?))?;
    let cluster = volume.cluster_size() as usize;
    let root = volume.inode(ntfs::mft::well_known::ROOT)?.reference();
    let directory = volume.transaction(|v| v.create(root, "mntr-fragments", Kind::Directory))?;
    let block = vec![0x5Au8; cluster];
    let mut pieces = Vec::with_capacity(files);
    for i in 0..files {
        let file = volume
            .transaction(|v| {
                let file = v.create(directory, &format!("piece-{i:05}"), Kind::File)?;
                v.write(file, 0, &block)?;
                Ok(file)
            })
            .map_err(|e| format!("piece {i}: {e}"))?;
        pieces.push(file);
    }
    let free = volume.free_cluster_count()?;
    let filler = volume.transaction(|v| v.create(directory, "filler", Kind::File))?;
    volume.transaction(|v| v.truncate(filler, free * cluster as u64)).map_err(|e| format!("filler of {free} clusters: {e}"))?;
    for i in (0..pieces.len()).step_by(2) {
        volume.transaction(|v| v.remove(directory, &format!("piece-{i:05}")))?;
    }
    volume.sync()?;
    volume.sync()?;
    let report = check(&volume)?;
    println!("pieces {files}, removed {}, free clusters {} (before filler {free})", files.div_ceil(2), volume.free_cluster_count()?,);
    println!("check errors {}", report.errors());
    Ok(report.errors() == 0)
}
