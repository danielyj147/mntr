use ntfs::Volume;
use ntfs::directory::{FileName, Namespace};
use ntfs::interop::{disk_to_mac, mac_to_disk};
use ntfs::mft::{AttributeType, FileReference, well_known};
use ntfs::volume::Inode;

use crate::errors::{FsError, FsResult};
use crate::mount::Filesystem;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(pub u64);

impl ItemId {
    pub(crate) fn reference(self) -> FileReference {
        FileReference(self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Timestamp(pub u64);

const NT_TICKS_TO_UNIX_EPOCH: i128 = 116_444_736_000_000_000;

impl Timestamp {
    pub fn unix_nanos(self) -> i128 {
        (self.0 as i128 - NT_TICKS_TO_UNIX_EPOCH) * 100
    }

    pub fn from_unix_nanos(nanos: i128) -> Self {
        Self((nanos / 100 + NT_TICKS_TO_UNIX_EPOCH).max(0) as u64)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attributes {
    pub id: ItemId,
    pub parent: ItemId,
    pub kind: Kind,
    pub size: u64,
    pub allocated: u64,
    pub links: u16,
    pub created: Timestamp,
    pub modified: Timestamp,
    pub changed: Timestamp,
    pub accessed: Timestamp,
    pub flags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub id: ItemId,
    pub kind: Kind,
    pub cookie: u64,
}

impl Filesystem {
    pub fn root(&self) -> FsResult<ItemId> {
        let _reader = self.shared.read();
        Ok(ItemId(self.shared.volume.root()?.reference().0))
    }

    pub fn attributes(&self, id: ItemId) -> FsResult<Attributes> {
        let _reader = self.shared.read();
        let volume = &self.shared.volume;
        attributes_of(volume, &inode(volume, id)?)
    }

    pub fn lookup(&self, directory: ItemId, name: &str) -> FsResult<Attributes> {
        let _reader = self.shared.read();
        let volume = &self.shared.volume;
        let parent = inode(volume, directory)?;
        if !parent.is_directory() {
            return Err(FsError::NotADirectory);
        }
        let reference = volume.lookup(&parent, &mac_to_disk(name))?;
        if hidden_from_listing(directory, reference) {
            return Err(FsError::NotFound);
        }
        attributes_of(volume, &volume.inode_by_reference(reference)?)
    }

    pub fn read_directory(&self, directory: ItemId, cookie: u64, limit: usize) -> FsResult<(Vec<Entry>, u64)> {
        let _reader = self.shared.read();
        let volume = &self.shared.volume;
        let parent = inode(volume, directory)?;
        let verifier = parent.standard_information()?.changed;
        let mut entries = Vec::new();
        let visible = volume.list(&parent)?.into_iter().filter(|e| e.file_name.namespace != Namespace::Dos && !hidden_from_listing(directory, e.reference));
        for (index, entry) in visible.enumerate().skip(cookie as usize).take(limit) {
            entries.push(Entry {
                name: disk_to_mac(&String::from_utf16_lossy(&entry.file_name.name)),
                id: ItemId(entry.reference.0),
                kind: if entry.file_name.attributes & DIRECTORY_FLAG != 0 { Kind::Directory } else { Kind::File },
                cookie: index as u64 + 1,
            });
        }
        Ok((entries, verifier))
    }

    pub fn place(&self, id: ItemId) -> FsResult<(ItemId, String)> {
        let _reader = self.shared.read();
        let item = inode(&self.shared.volume, id)?;
        let name = file_names(&item)?.into_iter().find(|n| n.namespace != Namespace::Dos).ok_or(FsError::NotFound)?;
        Ok((ItemId(name.parent.0), disk_to_mac(&String::from_utf16_lossy(&name.name))))
    }

    pub fn read_directory_after(&self, directory: ItemId, after: Option<&str>, limit: usize) -> FsResult<(Vec<Entry>, u64)> {
        let _reader = self.shared.read();
        let volume = &self.shared.volume;
        let parent = inode(volume, directory)?;
        let verifier = parent.standard_information()?.changed;
        let after: Option<Vec<u16>> = after.map(|name| mac_to_disk(name).encode_utf16().collect());
        let _ = volume.prefetch_index(&parent);
        let entries = volume
            .list(&parent)?
            .into_iter()
            .filter(|e| e.file_name.namespace != Namespace::Dos && !hidden_from_listing(directory, e.reference))
            .filter(|e| after.as_ref().is_none_or(|after| volume.upcase.collate(&e.file_name.name, after) == std::cmp::Ordering::Greater))
            .take(limit)
            .map(|entry| Entry {
                name: disk_to_mac(&String::from_utf16_lossy(&entry.file_name.name)),
                id: ItemId(entry.reference.0),
                kind: if entry.file_name.attributes & DIRECTORY_FLAG != 0 { Kind::Directory } else { Kind::File },
                cookie: 0,
            })
            .collect::<Vec<Entry>>();
        let _ = volume.prefetch_records(entries.iter().map(|e| e.id.reference().record()));
        Ok((entries, verifier))
    }
}

const DIRECTORY_FLAG: u32 = 0x1000_0000;

fn hidden_from_listing(directory: ItemId, entry: FileReference) -> bool {
    directory.reference().record() == well_known::ROOT && entry.record() < well_known::FIRST_USER
}

pub(crate) fn inode(volume: &Volume, id: ItemId) -> FsResult<Inode> {
    match volume.inode_by_reference(id.reference()) {
        Ok(inode) if inode.base.in_use() => Ok(inode),
        Ok(_) | Err(ntfs::Error::NotFound) => Err(FsError::Stale),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn attributes_of(volume: &Volume, inode: &Inode) -> FsResult<Attributes> {
    let information = inode.standard_information()?;
    let names = file_names(inode)?;
    let primary = names.iter().find(|n| n.namespace != Namespace::Dos);
    let (size, allocated) = match inode.stream(AttributeType::DATA, &[])? {
        Some(ntfs::data::Stream::NonResident(layout)) => (layout.data_size, layout.allocated_size),
        Some(stream) => (stream.size(), stream.size().next_multiple_of(8)),
        None => (0, 0),
    };
    let parent = match primary {
        Some(name) => ItemId(name.parent.0),
        None => ItemId(volume.root()?.reference().0),
    };
    Ok(Attributes {
        id: ItemId(inode.reference().0),
        parent,
        kind: if inode.is_directory() { Kind::Directory } else { Kind::File },
        size,
        allocated,
        links: names.iter().filter(|n| n.namespace != Namespace::Dos).count() as u16,
        created: Timestamp(information.created),
        modified: Timestamp(information.modified),
        changed: Timestamp(information.changed),
        accessed: Timestamp(information.accessed),
        flags: information.attributes,
    })
}

fn file_names(inode: &Inode) -> FsResult<Vec<FileName>> {
    let mut names = Vec::new();
    for attribute in inode.find(AttributeType::FILE_NAME, &[])? {
        names.push(FileName::parse(attribute.resident_value()?)?);
    }
    Ok(names)
}
