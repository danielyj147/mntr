use crate::disk::{apply_fixups, le16, le32, le64, protect_fixups};
use crate::error::{Result, corrupt};
use crate::mft::attribute::Attribute;
use crate::mft::reference::FileReference;

pub struct RecordFlags;

impl RecordFlags {
    pub const IN_USE: u16 = 0x0001;
    pub const DIRECTORY: u16 = 0x0002;
    pub const EXTEND: u16 = 0x0004;
    pub const VIEW_INDEX: u16 = 0x0008;
}

#[derive(Clone)]
pub struct FileRecord {
    pub number: u64,
    bytes: Vec<u8>,
}

impl FileRecord {
    pub fn parse(number: u64, mut bytes: Vec<u8>) -> Result<Self> {
        apply_fixups(&mut bytes, b"FILE")?;
        let record = Self { number, bytes };
        let used = record.bytes_in_use()? as usize;
        let first = record.first_attribute_offset()? as usize;
        if used > record.bytes.len() || first < 0x18 || first >= used || !first.is_multiple_of(8) {
            return corrupt(format!("record {number}: bad layout (first attribute {first}, used {used})"));
        }
        Ok(record)
    }

    pub fn blank(number: u64, record_size: usize, sequence: u16) -> Self {
        const UPDATE_SEQUENCE_OFFSET: usize = 0x30;
        let sectors = record_size / 512;
        let first_attribute = (UPDATE_SEQUENCE_OFFSET + 2 * (sectors + 1)).next_multiple_of(8);
        let mut bytes = vec![0u8; record_size];
        bytes[0..4].copy_from_slice(b"FILE");
        put16(&mut bytes, 0x04, UPDATE_SEQUENCE_OFFSET as u16);
        put16(&mut bytes, 0x06, (sectors + 1) as u16);
        put16(&mut bytes, 0x10, sequence);
        put16(&mut bytes, 0x14, first_attribute as u16);
        put32(&mut bytes, 0x18, (first_attribute + 8) as u32);
        put32(&mut bytes, 0x1C, record_size as u32);
        put32(&mut bytes, 0x2C, number as u32);
        put16(&mut bytes, UPDATE_SEQUENCE_OFFSET, 1);
        put32(&mut bytes, first_attribute, 0xFFFF_FFFF);
        Self { number, bytes }
    }

    pub fn to_disk(&self) -> Result<Vec<u8>> {
        let mut out = self.bytes.clone();
        protect_fixups(&mut out)?;
        Ok(out)
    }

    pub(crate) fn bytes_mut(&mut self) -> &mut Vec<u8> {
        &mut self.bytes
    }

    pub fn set_sequence(&mut self, sequence: u16) {
        put16(&mut self.bytes, 0x10, sequence);
    }

    pub fn set_link_count(&mut self, links: u16) {
        put16(&mut self.bytes, 0x12, links);
    }

    pub fn set_flags(&mut self, flags: u16) {
        put16(&mut self.bytes, 0x16, flags);
    }

    pub fn set_base(&mut self, base: FileReference) {
        self.bytes[0x20..0x28].copy_from_slice(&base.0.to_le_bytes());
    }

    pub fn next_instance(&self) -> u16 {
        le16(&self.bytes, 0x28).unwrap_or(0)
    }

    pub(crate) fn set_next_instance(&mut self, instance: u16) {
        put16(&mut self.bytes, 0x28, instance);
    }

    pub fn is_blank(bytes: &[u8]) -> bool {
        bytes[0..4] == [0, 0, 0, 0]
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn sequence(&self) -> u16 {
        le16(&self.bytes, 0x10).unwrap_or(0)
    }

    pub fn link_count(&self) -> u16 {
        le16(&self.bytes, 0x12).unwrap_or(0)
    }

    pub fn flags(&self) -> u16 {
        le16(&self.bytes, 0x16).unwrap_or(0)
    }

    pub fn in_use(&self) -> bool {
        self.flags() & RecordFlags::IN_USE != 0
    }

    pub fn is_directory(&self) -> bool {
        self.flags() & RecordFlags::DIRECTORY != 0
    }

    pub fn base(&self) -> FileReference {
        FileReference(le64(&self.bytes, 0x20).unwrap_or(0))
    }

    pub fn is_extension(&self) -> bool {
        self.base().0 != 0
    }

    pub fn reference(&self) -> FileReference {
        FileReference::new(self.number, self.sequence())
    }

    pub fn attributes(&self) -> Attributes<'_> {
        Attributes { record: self, offset: self.first_attribute_offset().unwrap_or(0) as usize, done: false }
    }

    pub(crate) fn first_attribute_offset(&self) -> Result<u16> {
        le16(&self.bytes, 0x14)
    }

    pub(crate) fn bytes_in_use(&self) -> Result<u32> {
        le32(&self.bytes, 0x18)
    }
}

pub(crate) fn put16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

pub(crate) fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

pub(crate) fn put64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

pub struct Attributes<'a> {
    record: &'a FileRecord,
    offset: usize,
    done: bool,
}

impl<'a> Iterator for Attributes<'a> {
    type Item = Result<Attribute<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        let bytes = &self.record.bytes;
        let used = self.record.bytes_in_use().unwrap_or(0) as usize;
        let item = (|| {
            let type_code = le32(bytes, self.offset)?;
            if type_code == 0xFFFF_FFFF {
                return Ok(None);
            }
            let length = le32(bytes, self.offset + 4)? as usize;
            if length < 0x18 || !length.is_multiple_of(8) || self.offset + length > used {
                return corrupt(format!("record {}: attribute at {} has bad length {length}", self.record.number, self.offset));
            }
            let attribute = Attribute::parse(&bytes[self.offset..self.offset + length])?;
            self.offset += length;
            Ok(Some(attribute))
        })();
        match item {
            Ok(Some(attribute)) => Some(Ok(attribute)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}
