use crate::disk::{le32, le64};
use crate::error::Result;

pub struct FileAttributes;

impl FileAttributes {
    pub const READONLY: u32 = 0x0001;
    pub const HIDDEN: u32 = 0x0002;
    pub const SYSTEM: u32 = 0x0004;
    pub const DIRECTORY: u32 = 0x0010;
    pub const ARCHIVE: u32 = 0x0020;
    pub const SPARSE_FILE: u32 = 0x0200;
    pub const REPARSE_POINT: u32 = 0x0400;
    pub const COMPRESSED: u32 = 0x0800;
    pub const OFFLINE: u32 = 0x1000;
    pub const NOT_CONTENT_INDEXED: u32 = 0x2000;
    pub const ENCRYPTED: u32 = 0x4000;
    pub const DUP_FILE_NAME_INDEX_PRESENT: u32 = 0x1000_0000;
}

#[derive(Debug, Clone)]
pub struct StandardInformation {
    pub created: u64,
    pub modified: u64,
    pub changed: u64,
    pub accessed: u64,
    pub attributes: u32,
    pub owner_id: Option<u32>,
    pub security_id: Option<u32>,
}

impl StandardInformation {
    pub fn parse(value: &[u8]) -> Result<Self> {
        let extended = value.len() >= 0x48;
        Ok(Self {
            created: le64(value, 0x00)?,
            modified: le64(value, 0x08)?,
            changed: le64(value, 0x10)?,
            accessed: le64(value, 0x18)?,
            attributes: le32(value, 0x20)?,
            owner_id: if extended { Some(le32(value, 0x30)?) } else { None },
            security_id: if extended { Some(le32(value, 0x34)?) } else { None },
        })
    }
}

const UNIX_EPOCH_AS_NT: u64 = 116_444_736_000_000_000;

pub fn nt_time_to_unix(nt: u64) -> (i64, u32) {
    let delta = nt as i128 - UNIX_EPOCH_AS_NT as i128;
    let seconds = delta.div_euclid(10_000_000) as i64;
    let nanos = (delta.rem_euclid(10_000_000) * 100) as u32;
    (seconds, nanos)
}
