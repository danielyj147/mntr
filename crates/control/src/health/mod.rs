use std::path::Path;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::disk::{Access, FileDevice};
use ntfs::volume::Health;

pub fn probe(node: &str) -> Result<Health, String> {
    let raw = node.replacen("/dev/disk", "/dev/rdisk", 1);
    let device = FileDevice::open(Path::new(&raw), Access::ReadOnly).map_err(|e| format!("{raw}: {e}"))?;
    let volume = Volume::open(Arc::new(device)).map_err(|e| format!("{raw}: {e}"))?;
    volume.health().map_err(|e| format!("{raw}: {e}"))
}
