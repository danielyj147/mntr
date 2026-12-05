use crate::disk::{le32, le64, read_utf16};
use crate::error::Result;
use crate::mft::FileReference;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Namespace {
    Posix,
    Win32,
    Dos,
    Win32AndDos,
    Unknown(u8),
}

impl Namespace {
    fn from(raw: u8) -> Self {
        match raw {
            0 => Self::Posix,
            1 => Self::Win32,
            2 => Self::Dos,
            3 => Self::Win32AndDos,
            other => Self::Unknown(other),
        }
    }

    pub fn is_dos_only(self) -> bool {
        self == Self::Dos
    }
}

#[derive(Debug, Clone)]
pub struct FileName {
    pub parent: FileReference,
    pub created: u64,
    pub modified: u64,
    pub changed: u64,
    pub accessed: u64,
    pub allocated_size: u64,
    pub data_size: u64,
    pub attributes: u32,
    pub reparse_tag: u32,
    pub namespace: Namespace,
    pub name: Vec<u16>,
}

impl FileName {
    pub fn parse(value: &[u8]) -> Result<Self> {
        let length = *value.get(0x40).ok_or_else(|| crate::Error::Corrupt("$FILE_NAME truncated".into()))? as usize;
        Ok(Self {
            parent: FileReference(le64(value, 0x00)?),
            created: le64(value, 0x08)?,
            modified: le64(value, 0x10)?,
            changed: le64(value, 0x18)?,
            accessed: le64(value, 0x20)?,
            allocated_size: le64(value, 0x28)?,
            data_size: le64(value, 0x30)?,
            attributes: le32(value, 0x38)?,
            reparse_tag: le32(value, 0x3C)?,
            namespace: Namespace::from(value[0x41]),
            name: read_utf16(value, 0x42, length)?,
        })
    }

    pub fn name_string(&self) -> String {
        String::from_utf16_lossy(&self.name)
    }
}
