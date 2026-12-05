use crate::data::{Run, decode_runs};
use crate::disk::{le16, le32, le64, read_utf16, slice};
use crate::error::{Result, corrupt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AttributeType(pub u32);

impl AttributeType {
    pub const STANDARD_INFORMATION: Self = Self(0x10);
    pub const ATTRIBUTE_LIST: Self = Self(0x20);
    pub const FILE_NAME: Self = Self(0x30);
    pub const OBJECT_ID: Self = Self(0x40);
    pub const SECURITY_DESCRIPTOR: Self = Self(0x50);
    pub const VOLUME_NAME: Self = Self(0x60);
    pub const VOLUME_INFORMATION: Self = Self(0x70);
    pub const DATA: Self = Self(0x80);
    pub const INDEX_ROOT: Self = Self(0x90);
    pub const INDEX_ALLOCATION: Self = Self(0xA0);
    pub const BITMAP: Self = Self(0xB0);
    pub const REPARSE_POINT: Self = Self(0xC0);
    pub const EA_INFORMATION: Self = Self(0xD0);
    pub const EA: Self = Self(0xE0);
    pub const LOGGED_UTILITY_STREAM: Self = Self(0x100);

    pub fn label(self) -> String {
        match self {
            Self::STANDARD_INFORMATION => "$STANDARD_INFORMATION".into(),
            Self::ATTRIBUTE_LIST => "$ATTRIBUTE_LIST".into(),
            Self::FILE_NAME => "$FILE_NAME".into(),
            Self::OBJECT_ID => "$OBJECT_ID".into(),
            Self::SECURITY_DESCRIPTOR => "$SECURITY_DESCRIPTOR".into(),
            Self::VOLUME_NAME => "$VOLUME_NAME".into(),
            Self::VOLUME_INFORMATION => "$VOLUME_INFORMATION".into(),
            Self::DATA => "$DATA".into(),
            Self::INDEX_ROOT => "$INDEX_ROOT".into(),
            Self::INDEX_ALLOCATION => "$INDEX_ALLOCATION".into(),
            Self::BITMAP => "$BITMAP".into(),
            Self::REPARSE_POINT => "$REPARSE_POINT".into(),
            Self::EA_INFORMATION => "$EA_INFORMATION".into(),
            Self::EA => "$EA".into(),
            Self::LOGGED_UTILITY_STREAM => "$LOGGED_UTILITY_STREAM".into(),
            Self(other) => format!("type {other:#x}"),
        }
    }
}

pub struct AttributeFlags;

impl AttributeFlags {
    pub const COMPRESSED: u16 = 0x0001;
    pub const ENCRYPTED: u16 = 0x4000;
    pub const SPARSE: u16 = 0x8000;
}

#[derive(Clone, Copy)]
pub struct Attribute<'a> {
    bytes: &'a [u8],
}

#[derive(Debug, Clone)]
pub struct NonResident {
    pub lowest_vcn: u64,
    pub highest_vcn: u64,
    pub compression_unit: u8,
    pub allocated_size: u64,
    pub data_size: u64,
    pub initialized_size: u64,
    pub compressed_size: Option<u64>,
    pub runs: Vec<Run>,
}

impl<'a> Attribute<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        let attribute = Self { bytes };
        let name_end = attribute.name_offset()? as usize + attribute.name_length() as usize * 2;
        if name_end > bytes.len() {
            return corrupt(format!("{} name extends past attribute", attribute.kind().label()));
        }
        if attribute.is_resident() {
            let start = le16(bytes, 0x14)? as usize;
            let length = le32(bytes, 0x10)? as usize;
            if start.checked_add(length).is_none_or(|end| end > bytes.len()) {
                return corrupt(format!("{} resident value extends past attribute", attribute.kind().label()));
            }
        } else if bytes.len() < 0x40 {
            return corrupt(format!("{} non-resident header truncated", attribute.kind().label()));
        }
        Ok(attribute)
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    pub fn kind(&self) -> AttributeType {
        AttributeType(le32(self.bytes, 0).unwrap_or(0))
    }

    pub fn is_resident(&self) -> bool {
        self.bytes[8] == 0
    }

    pub fn name_length(&self) -> u8 {
        self.bytes[9]
    }

    fn name_offset(&self) -> Result<u16> {
        le16(self.bytes, 0x0A)
    }

    pub fn name_units(&self) -> Vec<u16> {
        read_utf16(self.bytes, self.name_offset().unwrap_or(0) as usize, self.name_length() as usize).unwrap_or_default()
    }

    pub fn name(&self) -> String {
        String::from_utf16_lossy(&self.name_units())
    }

    pub fn flags(&self) -> u16 {
        le16(self.bytes, 0x0C).unwrap_or(0)
    }

    pub fn is_compressed(&self) -> bool {
        self.flags() & AttributeFlags::COMPRESSED != 0
    }

    pub fn is_encrypted(&self) -> bool {
        self.flags() & AttributeFlags::ENCRYPTED != 0
    }

    pub fn is_sparse(&self) -> bool {
        self.flags() & AttributeFlags::SPARSE != 0
    }

    pub fn instance(&self) -> u16 {
        le16(self.bytes, 0x0E).unwrap_or(0)
    }

    pub fn resident_value(&self) -> Result<&'a [u8]> {
        if !self.is_resident() {
            return corrupt(format!("{} expected resident", self.kind().label()));
        }
        let start = le16(self.bytes, 0x14)? as usize;
        let length = le32(self.bytes, 0x10)? as usize;
        slice(self.bytes, start, length)
    }

    pub fn non_resident(&self) -> Result<NonResident> {
        if self.is_resident() {
            return corrupt(format!("{} expected non-resident", self.kind().label()));
        }
        let b = self.bytes;
        let lowest_vcn = le64(b, 0x10)?;
        let highest_vcn = le64(b, 0x18)?;
        let runs_offset = le16(b, 0x20)? as usize;
        let compression_unit = b[0x22];
        let has_compressed_size = (self.is_compressed() || self.is_sparse()) && runs_offset >= 0x48;
        if runs_offset > b.len() {
            return corrupt(format!("{} mapping pairs offset past attribute", self.kind().label()));
        }
        let runs = decode_runs(&b[runs_offset..], lowest_vcn)?;
        Ok(NonResident {
            lowest_vcn,
            highest_vcn,
            compression_unit,
            allocated_size: le64(b, 0x28)?,
            data_size: le64(b, 0x30)?,
            initialized_size: le64(b, 0x38)?,
            compressed_size: if has_compressed_size { Some(le64(b, 0x40)?) } else { None },
            runs,
        })
    }

    pub fn value_size(&self) -> u64 {
        if self.is_resident() { le32(self.bytes, 0x10).unwrap_or(0) as u64 } else { le64(self.bytes, 0x30).unwrap_or(0) }
    }
}
