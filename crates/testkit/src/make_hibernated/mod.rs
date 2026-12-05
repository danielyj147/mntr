use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::check::check;
use ntfs::disk::{Access, FileDevice};
use ntfs::files::Kind;
use ntfs::volume::HibernationState;

pub fn run(source: PathBuf, target: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let _ = std::fs::remove_file(&target);
    Command::new("cp").arg("-c").arg(&source).arg(&target).status()?;
    let volume = Volume::open(Arc::new(FileDevice::open(&target, Access::WriteImage)?))?;
    let root = volume.inode(ntfs::mft::well_known::ROOT)?.reference();
    let mut image = vec![0u8; 64 * 1024];
    image[..4].copy_from_slice(b"HIBR");
    volume.transaction(|v| {
        let file = v.create(root, "hiberfil.sys", Kind::File)?;
        v.write(file, 0, &image)
    })?;
    volume.sync()?;
    let health = volume.health()?;
    let report = check(&volume)?;
    println!("hibernated {}", health.hibernation == HibernationState::Hibernated);
    println!("writable {:?}", health.writable());
    println!("check errors {}", report.errors());
    Ok(health.hibernation == HibernationState::Hibernated && report.errors() == 0)
}
