mod codec;
mod storage;

pub use codec::{ENTRY_NAME_OFFSET, encode, entry_length, spans};

use std::cmp::Ordering;

use crate::Volume;
use crate::directory::UpcaseTable;
use crate::disk::{le16, le32, read_utf16};
use crate::error::{Error, Result};
use crate::mft::{AttributeListEntry, AttributeType, FileRecord, FileReference, Slot, parse_attribute_list};

impl Volume {
    pub(crate) fn insert_listed(&self, base: &mut FileRecord, attribute: Vec<u8>) -> Result<u16> {
        let kind = AttributeType(le32(&attribute, 0)?);
        let name = read_utf16(&attribute, le16(&attribute, 0x0A)? as usize, attribute[9] as usize)?;
        let list_in_base = base.slot(AttributeType::ATTRIBUTE_LIST, &[])?.is_some_and(|slot| base.bytes()[slot.offset + 8] == 0);
        let entry_cost = if list_in_base { (0x1A + 2 * name.len()).next_multiple_of(8) } else { 0 };
        self.make_room(base, attribute.len() + entry_cost)?;
        let Some(mut value) = self.list_value(base)? else {
            return base.insert_attribute(&self.upcase, attribute);
        };
        let instance = match base.insert_attribute(&self.upcase, attribute.clone()) {
            Err(Error::NoSpace(_)) if self.make_room_by_moving_list(base, &value)? => base.insert_attribute(&self.upcase, attribute)?,
            outcome => outcome?,
        };
        let entry = AttributeListEntry { kind, name, lowest_vcn: 0, record: base.reference(), instance };
        let at = insertion_offset(&value, &self.upcase, &entry)?;
        value.splice(at..at, encode(std::slice::from_ref(&entry)));
        self.store_list(base, &value)?;
        Ok(instance)
    }

    pub(crate) fn remove_listed(&self, base: &mut FileRecord, slot: &Slot) -> Result<()> {
        let instance = le16(base.bytes(), slot.offset + 0x0E)?;
        let listed = base.slot(AttributeType::ATTRIBUTE_LIST, &[])?.is_some();
        base.remove_attribute(slot)?;
        if listed {
            self.update_list(base, &[(base.reference(), instance, slot.kind)], &[])?;
        }
        Ok(())
    }

    pub(crate) fn update_list(&self, base: &mut FileRecord, removed: &[(FileReference, u16, AttributeType)], added: &[AttributeListEntry]) -> Result<()> {
        let mut value = self.list_value(base)?.ok_or(Error::NotFound)?;
        for &(record, instance, kind) in removed {
            let entries = parse_attribute_list(&value)?;
            let matching: Vec<(usize, usize)> =
                entries.iter().zip(spans(&value)).filter(|(e, _)| e.record.record() == record.record() && e.instance == instance && e.kind == kind).map(|(_, span)| span).collect();
            let [(start, end)] = matching[..] else {
                return Err(Error::Corrupt(format!("record {}: instance {instance} of record {} is listed {} times", base.number, record.record(), matching.len())));
            };
            value.drain(start..end);
        }
        for entry in added {
            let at = insertion_offset(&value, &self.upcase, entry)?;
            value.splice(at..at, encode(std::slice::from_ref(entry)));
        }
        self.store_list(base, &value)
    }
}

pub fn insertion_offset(value: &[u8], upcase: &UpcaseTable, entry: &AttributeListEntry) -> Result<usize> {
    let entries = parse_attribute_list(value)?;
    let spans = spans(value);
    Ok(entries.iter().zip(&spans).find(|(e, _)| order(upcase, e, entry) == Ordering::Greater).map_or(value.len(), |(_, &(start, _))| start))
}

pub fn order(upcase: &UpcaseTable, a: &AttributeListEntry, b: &AttributeListEntry) -> Ordering {
    a.kind.cmp(&b.kind).then_with(|| upcase.collate(&a.name, &b.name)).then(a.lowest_vcn.cmp(&b.lowest_vcn))
}
