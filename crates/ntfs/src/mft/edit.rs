use std::cmp::Ordering;

use crate::directory::UpcaseTable;
use crate::disk::{le16, le32, read_utf16};
use crate::error::{Error, Result, corrupt};
use crate::mft::AttributeType;
use crate::mft::record::{FileRecord, put16, put32};

const END_MARKER: u32 = 0xFFFF_FFFF;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub offset: usize,
    pub length: usize,
    pub kind: AttributeType,
    pub name: Vec<u16>,
}

impl FileRecord {
    pub fn slots(&self) -> Result<Vec<Slot>> {
        let bytes = self.bytes();
        let mut offset = self.first_attribute_offset()? as usize;
        let mut out = Vec::new();
        loop {
            let kind = le32(bytes, offset)?;
            if kind == END_MARKER {
                return Ok(out);
            }
            let length = le32(bytes, offset + 4)? as usize;
            if length < 0x18 || !length.is_multiple_of(8) || offset + length > bytes.len() {
                return corrupt(format!("record {}: attribute at {offset} has bad length {length}", self.number));
            }
            let name = read_utf16(bytes, offset + le16(bytes, offset + 0x0A)? as usize, bytes[offset + 9] as usize)?;
            out.push(Slot { offset, length, kind: AttributeType(kind), name });
            offset += length;
        }
    }

    pub fn slot(&self, kind: AttributeType, name: &[u16]) -> Result<Option<Slot>> {
        Ok(self.slots()?.into_iter().find(|s| s.kind == kind && s.name == name))
    }

    pub fn free_bytes(&self) -> usize {
        self.bytes().len() - self.bytes_in_use().unwrap_or(0) as usize
    }

    pub fn insert_attribute(&mut self, upcase: &UpcaseTable, mut attribute: Vec<u8>) -> Result<u16> {
        let kind = AttributeType(le32(&attribute, 0)?);
        let name = read_utf16(&attribute, le16(&attribute, 0x0A)? as usize, attribute[9] as usize)?;
        let position =
            self.slots()?.into_iter().find(|s| s.kind > kind || (s.kind == kind && upcase.collate(&s.name, &name) == Ordering::Greater)).map_or_else(|| self.end_offset(), |s| Ok(s.offset))?;
        let instance = self.next_instance();
        put16(&mut attribute, 0x0E, instance);
        self.splice(position, 0, &attribute)?;
        self.set_next_instance(instance.wrapping_add(1));
        Ok(instance)
    }

    pub fn remove_attribute(&mut self, slot: &Slot) -> Result<()> {
        self.splice(slot.offset, slot.length, &[])
    }

    pub fn replace_attribute(&mut self, slot: &Slot, mut attribute: Vec<u8>) -> Result<()> {
        let instance = le16(self.bytes(), slot.offset + 0x0E)?;
        put16(&mut attribute, 0x0E, instance);
        self.splice(slot.offset, slot.length, &attribute)
    }

    fn end_offset(&self) -> Result<usize> {
        Ok(self.bytes_in_use()? as usize - 8)
    }

    fn splice(&mut self, at: usize, remove: usize, insert: &[u8]) -> Result<()> {
        let used = self.bytes_in_use()? as usize;
        let capacity = self.bytes().len();
        let new_used = used - remove + insert.len();
        if new_used > capacity {
            return Err(Error::NoSpace(format!("record {} needs {new_used} of {capacity} bytes", self.number)));
        }
        let bytes = self.bytes_mut();
        let tail: Vec<u8> = bytes[at + remove..used].to_vec();
        bytes[at..at + insert.len()].copy_from_slice(insert);
        bytes[at + insert.len()..at + insert.len() + tail.len()].copy_from_slice(&tail);
        bytes[new_used..used.max(new_used)].fill(0);
        put32(bytes, 0x18, new_used as u32);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Run;
    use crate::mft::{Extent, non_resident_attribute, resident_attribute};

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn blank_record_round_trips_through_fixups() {
        let record = FileRecord::blank(77, 1024, 3);
        let parsed = FileRecord::parse(77, record.to_disk().unwrap()).unwrap();
        assert_eq!(parsed.sequence(), 3);
        assert_eq!(parsed.slots().unwrap(), vec![]);
        assert_eq!(parsed.free_bytes(), 1024 - 0x40);
    }

    #[test]
    fn inserts_keep_type_and_name_order_and_number_instances() {
        let upcase = UpcaseTable::identity();
        let mut record = FileRecord::blank(9, 1024, 1);
        let runs = [Run { vcn: 0, lcn: Some(1000), length: 4 }];
        let extent = Extent { lowest_vcn: 0, runs: &runs, allocated_size: 16384, data_size: 16000, initialized_size: 16000 };
        record.insert_attribute(&upcase, non_resident_attribute(AttributeType::DATA, &[], &extent)).unwrap();
        record.insert_attribute(&upcase, resident_attribute(AttributeType::DATA, &units("zeta"), b"z", false)).unwrap();
        record.insert_attribute(&upcase, resident_attribute(AttributeType::DATA, &units("Alpha"), b"a", false)).unwrap();
        record.insert_attribute(&upcase, resident_attribute(AttributeType::STANDARD_INFORMATION, &[], &[0; 72], false)).unwrap();
        let order: Vec<(u32, String)> = record.slots().unwrap().iter().map(|s| (s.kind.0, String::from_utf16_lossy(&s.name))).collect();
        assert_eq!(order, vec![(0x10, "".into()), (0x80, "".into()), (0x80, "Alpha".into()), (0x80, "zeta".into())]);
        assert_eq!(record.next_instance(), 4);
        let parsed = FileRecord::parse(9, record.to_disk().unwrap()).unwrap();
        let attributes: Vec<_> = parsed.attributes().collect::<Result<_>>().unwrap();
        assert_eq!(attributes.iter().map(|a| a.instance()).collect::<Vec<_>>(), vec![3, 0, 2, 1]);
        assert_eq!(attributes[1].non_resident().unwrap().runs, runs.to_vec());
        assert_eq!(attributes[1].non_resident().unwrap().highest_vcn, 3);
        assert_eq!(attributes[2].resident_value().unwrap(), b"a");
    }

    #[test]
    fn remove_and_replace_shift_the_tail() {
        let upcase = UpcaseTable::identity();
        let mut record = FileRecord::blank(9, 1024, 1);
        record.insert_attribute(&upcase, resident_attribute(AttributeType::STANDARD_INFORMATION, &[], &[1; 72], false)).unwrap();
        record.insert_attribute(&upcase, resident_attribute(AttributeType::DATA, &[], b"hello", false)).unwrap();
        let used = record.bytes_in_use().unwrap();
        let data = record.slot(AttributeType::DATA, &[]).unwrap().unwrap();
        record.replace_attribute(&data, resident_attribute(AttributeType::DATA, &[], &[7; 40], false)).unwrap();
        assert_eq!(record.bytes_in_use().unwrap(), used + 32);
        let parsed = FileRecord::parse(9, record.to_disk().unwrap()).unwrap();
        let value = parsed.attributes().nth(1).unwrap().unwrap();
        assert_eq!(value.resident_value().unwrap(), &[7; 40]);
        assert_eq!(value.instance(), 1);
        let si = record.slot(AttributeType::STANDARD_INFORMATION, &[]).unwrap().unwrap();
        record.remove_attribute(&si).unwrap();
        assert_eq!(record.slots().unwrap().len(), 1);
        assert_eq!(record.slots().unwrap()[0].offset, si.offset);
        FileRecord::parse(9, record.to_disk().unwrap()).unwrap();
    }

    #[test]
    fn refuses_to_overflow_the_record() {
        let upcase = UpcaseTable::identity();
        let mut record = FileRecord::blank(9, 1024, 1);
        let before = record.bytes().to_vec();
        let huge = resident_attribute(AttributeType::DATA, &[], &[0; 1000], false);
        assert!(matches!(record.insert_attribute(&upcase, huge), Err(Error::NoSpace(_))));
        assert_eq!(record.bytes(), &before[..]);
    }
}
