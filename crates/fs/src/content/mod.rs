use ntfs::files::Times;

use crate::errors::FsResult;
use crate::items::{Attributes, ItemId, Timestamp, attributes_of, inode};
use crate::mount::Filesystem;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NewTimes {
    pub created: Option<Timestamp>,
    pub modified: Option<Timestamp>,
    pub changed: Option<Timestamp>,
    pub accessed: Option<Timestamp>,
}

impl Filesystem {
    pub fn read(&self, id: ItemId, offset: u64, buf: &mut [u8]) -> FsResult<usize> {
        self.shared.readahead.read(id, offset, buf, |buf| {
            let _reader = self.shared.read();
            let volume = &self.shared.volume;
            Ok(volume.read_data(&inode(volume, id)?, &[], offset, buf)?)
        })
    }

    pub fn write(&self, id: ItemId, offset: u64, data: &[u8]) -> FsResult<()> {
        self.shared.change(|v| v.write(id.reference(), offset, data))
    }

    pub fn truncate(&self, id: ItemId, size: u64) -> FsResult<()> {
        self.shared.change(|v| v.truncate(id.reference(), size))
    }

    pub fn set_times(&self, id: ItemId, times: NewTimes) -> FsResult<Attributes> {
        let stamp = |t: Option<Timestamp>| t.map(|t| t.0);
        let wanted = Times { created: stamp(times.created), modified: stamp(times.modified), changed: stamp(times.changed), accessed: stamp(times.accessed) };
        self.shared.change(|v| v.set_times(id.reference(), wanted))?;
        let _reader = self.shared.read();
        attributes_of(&self.shared.volume, &inode(&self.shared.volume, id)?)
    }
}
