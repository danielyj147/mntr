use ntfs::files::Kind as EngineKind;
use ntfs::interop::mac_to_disk;

use crate::errors::FsResult;
use crate::items::{Attributes, ItemId, Kind, attributes_of};
use crate::mount::Filesystem;

impl Filesystem {
    pub fn create(&self, directory: ItemId, name: &str, kind: Kind) -> FsResult<Attributes> {
        let engine_kind = match kind {
            Kind::File => EngineKind::File,
            Kind::Directory => EngineKind::Directory,
        };
        let disk = mac_to_disk(name);
        let reference = self.shared.change(|v| v.create(directory.reference(), &disk, engine_kind))?;
        let _reader = self.shared.read();
        attributes_of(&self.shared.volume, &self.shared.volume.inode_by_reference(reference)?)
    }

    pub fn remove(&self, directory: ItemId, name: &str) -> FsResult<()> {
        let disk = mac_to_disk(name);
        self.shared.change(|v| v.remove(directory.reference(), &disk))
    }

    pub fn rename(&self, from_directory: ItemId, from: &str, to_directory: ItemId, to: &str, replace: bool) -> FsResult<()> {
        let (from, to) = (mac_to_disk(from), mac_to_disk(to));
        self.shared.change(|v| v.rename(from_directory.reference(), &from, to_directory.reference(), &to, replace))
    }
}
