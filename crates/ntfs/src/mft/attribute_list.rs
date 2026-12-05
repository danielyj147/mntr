use crate::disk::{le16, le32, le64, read_utf16};
use crate::error::{Result, corrupt};
use crate::mft::attribute::AttributeType;
use crate::mft::reference::FileReference;

#[derive(Debug, Clone)]
pub struct AttributeListEntry {
    pub kind: AttributeType,
    pub name: Vec<u16>,
    pub lowest_vcn: u64,
    pub record: FileReference,
    pub instance: u16,
}

pub fn parse_attribute_list(value: &[u8]) -> Result<Vec<AttributeListEntry>> {
    let mut entries = Vec::new();
    let mut offset = 0;
    while offset + 0x1A <= value.len() {
        let kind = le32(value, offset)?;
        let length = le16(value, offset + 4)? as usize;
        if kind == 0 && length == 0 {
            break;
        }
        if length < 0x1A || offset + length > value.len() {
            return corrupt(format!("attribute list entry at {offset} has bad length {length}"));
        }
        let name_length = value[offset + 6] as usize;
        let name_offset = value[offset + 7] as usize;
        entries.push(AttributeListEntry {
            kind: AttributeType(kind),
            name: read_utf16(&value[offset..offset + length], name_offset, name_length)?,
            lowest_vcn: le64(value, offset + 8)?,
            record: FileReference(le64(value, offset + 0x10)?),
            instance: le16(value, offset + 0x18)?,
        });
        offset += length;
    }
    Ok(entries)
}
