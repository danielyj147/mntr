use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::disk::{Access, FileDevice};
use ntfs::files::Kind;
use ntfs::transaction::BatchLimits;

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

pub fn run(fixture: PathBuf, files: usize) -> Outcome<bool> {
    let image = PathBuf::from("target/scratch/levels.img");
    let _ = std::fs::remove_file(&image);
    if !Command::new("cp").arg("-c").arg(&fixture).arg(&image).status()?.success() {
        return Err("clone failed".into());
    }
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::WriteImage)?))?;
    volume.set_batch_limits(BatchLimits::unbounded());
    let root = volume.root()?.base.reference();
    let folder = volume.transaction(|v| v.create(root, "levels", Kind::Directory))?;
    volume.sync()?;
    let provenance: Vec<u16> = "com.apple.provenance".encode_utf16().collect();
    let payload = vec![0x5Au8; 4096];
    let mut previous = 0;
    for index in 0..files {
        let file = volume.transaction(|v| v.create(folder, &format!("file-{index:04}"), Kind::File))?;
        let after_create = volume.disk.batch_state().levels;
        volume.transaction(|v| v.write_stream(file, &provenance, 0, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]))?;
        let after_stream = volume.disk.batch_state().levels;
        volume.transaction(|v| v.write(file, 0, &payload))?;
        let after_write = volume.disk.batch_state().levels;
        if after_write != previous {
            println!("file {index:4}: levels after create +{}, stream +{}, write +{} (total {after_write})", after_create - previous, after_stream - after_create, after_write - after_stream);
        }
        previous = after_write;
    }
    println!("{files} files: {} levels", volume.disk.batch_state().levels);
    volume.sync()?;
    Ok(true)
}
