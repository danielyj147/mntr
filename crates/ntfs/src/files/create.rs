use crate::Volume;
use crate::directory::{IndexEditor, Namespace, NodeEntry};
use crate::error::{Error, Result};
use crate::files::{I30, namespace_for, nt_now, validate_name};
use crate::mft::{AttributeType, FileAttributes, FileReference, RecordFlags, resident_attribute};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
}

impl Volume {
    pub fn create(&self, parent: FileReference, name: &str, kind: Kind) -> Result<FileReference> {
        self.require_transaction()?;
        let units = validate_name(name)?;
        let parent_inode = self.inode_by_reference(parent)?;
        if self.directory(&parent_inode)?.find(self, &units)?.is_some() {
            return Err(Error::Exists);
        }
        let directory = kind == Kind::Directory;
        let security_id = self.inherited_security_id(&parent_inode, directory)?;
        let mut record = self.allocate_record()?;
        self.barrier();

        let now = nt_now();
        let attributes = if directory { FileAttributes::DUP_FILE_NAME_INDEX_PRESENT } else { FileAttributes::ARCHIVE };
        let file_name = file_name_value(parent_inode.reference(), now, attributes, namespace_for(&units), &units);
        record.insert_attribute(&self.upcase, resident_attribute(AttributeType::STANDARD_INFORMATION, &[], &standard_information(now, attributes, security_id), false))?;
        record.insert_attribute(&self.upcase, resident_attribute(AttributeType::FILE_NAME, &[], &file_name, true))?;
        if directory {
            record.insert_attribute(&self.upcase, resident_attribute(AttributeType::INDEX_ROOT, &I30, &self.empty_index_root(), false))?;
            record.set_flags(RecordFlags::IN_USE | RecordFlags::DIRECTORY);
        } else {
            record.insert_attribute(&self.upcase, resident_attribute(AttributeType::DATA, &[], &[], false))?;
            record.set_flags(RecordFlags::IN_USE);
        }
        record.set_link_count(1);
        self.write_record(&record)?;
        self.barrier();

        let reference = FileReference::new(record.number, record.sequence());
        let mut editor = IndexEditor::open_for_insert(self, parent.record(), &I30)?;
        editor.insert(NodeEntry::leaf(reference.0, file_name))?;
        editor.flush()?;
        self.touch(parent.record(), false)?;
        Ok(reference)
    }

    fn empty_index_root(&self) -> Vec<u8> {
        let block = self.boot.index_block_size;
        let cluster = self.cluster_size();
        let per_block = if block >= cluster { block / cluster } else { block / 512 };
        let mut header = Vec::with_capacity(16);
        header.extend_from_slice(&AttributeType::FILE_NAME.0.to_le_bytes());
        header.extend_from_slice(&1u32.to_le_bytes());
        header.extend_from_slice(&block.to_le_bytes());
        header.extend_from_slice(&[per_block as u8, 0, 0, 0]);
        crate::directory::Node::empty_leaf().encode_root(&header)
    }
}

fn standard_information(now: u64, attributes: u32, security_id: u32) -> Vec<u8> {
    let mut value = vec![0u8; 0x48];
    for at in [0x00, 0x08, 0x10, 0x18] {
        value[at..at + 8].copy_from_slice(&now.to_le_bytes());
    }
    value[0x20..0x24].copy_from_slice(&attributes.to_le_bytes());
    value[0x34..0x38].copy_from_slice(&security_id.to_le_bytes());
    value
}

pub(crate) fn file_name_value(parent: FileReference, now: u64, attributes: u32, namespace: Namespace, name: &[u16]) -> Vec<u8> {
    let mut value = vec![0u8; 0x42 + name.len() * 2];
    value[0x00..0x08].copy_from_slice(&parent.0.to_le_bytes());
    for at in [0x08, 0x10, 0x18, 0x20] {
        value[at..at + 8].copy_from_slice(&now.to_le_bytes());
    }
    value[0x38..0x3C].copy_from_slice(&attributes.to_le_bytes());
    value[0x40] = name.len() as u8;
    value[0x41] = match namespace {
        Namespace::Posix => 0,
        Namespace::Win32 => 1,
        Namespace::Dos => 2,
        Namespace::Win32AndDos => 3,
        Namespace::Unknown(raw) => raw,
    };
    for (i, unit) in name.iter().enumerate() {
        value[0x42 + i * 2..0x44 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    value
}
