use crate::data::Stream;
use crate::error::Result;
use crate::mft::{AttributeType, FileAttributes};
use crate::volume::Inode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Duplicated {
    pub created: u64,
    pub modified: u64,
    pub changed: u64,
    pub accessed: u64,
    pub allocated_size: u64,
    pub data_size: u64,
    pub attributes: u32,
    pub reparse_or_ea: u32,
}

impl Duplicated {
    pub fn apply(&self, file_name_value: &mut [u8]) {
        file_name_value[0x08..0x10].copy_from_slice(&self.created.to_le_bytes());
        file_name_value[0x10..0x18].copy_from_slice(&self.modified.to_le_bytes());
        file_name_value[0x18..0x20].copy_from_slice(&self.changed.to_le_bytes());
        file_name_value[0x20..0x28].copy_from_slice(&self.accessed.to_le_bytes());
        file_name_value[0x28..0x30].copy_from_slice(&self.allocated_size.to_le_bytes());
        file_name_value[0x30..0x38].copy_from_slice(&self.data_size.to_le_bytes());
        file_name_value[0x38..0x3C].copy_from_slice(&self.attributes.to_le_bytes());
        file_name_value[0x3C..0x40].copy_from_slice(&self.reparse_or_ea.to_le_bytes());
    }
}

pub fn duplicated_of(inode: &Inode) -> Result<Duplicated> {
    let si = inode.standard_information()?;
    let directory = inode.is_directory();
    let (allocated_size, data_size) = match (directory, inode.stream(AttributeType::DATA, &[])?) {
        (false, Some(Stream::Resident(value))) => ((value.len() as u64).next_multiple_of(8), value.len() as u64),
        (false, Some(Stream::NonResident(layout))) => (layout.allocated_size, layout.data_size),
        _ => (0, 0),
    };
    let mut attributes = si.attributes;
    if directory {
        attributes |= FileAttributes::DUP_FILE_NAME_INDEX_PRESENT;
    }
    let reparse_or_ea = match inode.stream(AttributeType::REPARSE_POINT, &[])? {
        Some(Stream::Resident(value)) if value.len() >= 4 => u32::from_le_bytes(value[0..4].try_into().unwrap()),
        _ => match inode.stream(AttributeType::EA_INFORMATION, &[])? {
            Some(Stream::Resident(value)) if value.len() >= 8 => u32::from_le_bytes(value[4..8].try_into().unwrap()),
            _ => 0,
        },
    };
    Ok(Duplicated { created: si.created, modified: si.modified, changed: si.changed, accessed: si.accessed, allocated_size, data_size, attributes, reparse_or_ea })
}
