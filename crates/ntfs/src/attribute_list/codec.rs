use crate::mft::AttributeListEntry;

pub const ENTRY_NAME_OFFSET: usize = 0x1A;

pub fn entry_length(name_units: usize) -> usize {
    (ENTRY_NAME_OFFSET + 2 * name_units).next_multiple_of(8)
}

pub fn spans(value: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + ENTRY_NAME_OFFSET <= value.len() {
        let length = u16::from_le_bytes([value[at + 4], value[at + 5]]) as usize;
        if length == 0 || at + length > value.len() {
            break;
        }
        out.push((at, at + length));
        at += length;
    }
    out
}

pub fn encode(entries: &[AttributeListEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        let length = entry_length(entry.name.len());
        let start = out.len();
        out.resize(start + length, 0);
        let bytes = &mut out[start..];
        bytes[0x00..0x04].copy_from_slice(&entry.kind.0.to_le_bytes());
        bytes[0x04..0x06].copy_from_slice(&(length as u16).to_le_bytes());
        bytes[0x06] = entry.name.len() as u8;
        bytes[0x07] = ENTRY_NAME_OFFSET as u8;
        bytes[0x08..0x10].copy_from_slice(&entry.lowest_vcn.to_le_bytes());
        bytes[0x10..0x18].copy_from_slice(&entry.record.0.to_le_bytes());
        bytes[0x18..0x1A].copy_from_slice(&entry.instance.to_le_bytes());
        for (i, unit) in entry.name.iter().enumerate() {
            let at = ENTRY_NAME_OFFSET + 2 * i;
            bytes[at..at + 2].copy_from_slice(&unit.to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mft::{AttributeType, FileReference, parse_attribute_list};

    #[test]
    fn encoding_round_trips_through_the_parser() {
        let entries = vec![
            AttributeListEntry { kind: AttributeType::STANDARD_INFORMATION, name: vec![], lowest_vcn: 0, record: FileReference::new(40, 3), instance: 0 },
            AttributeListEntry { kind: AttributeType::INDEX_ALLOCATION, name: "$I30".encode_utf16().collect(), lowest_vcn: 7, record: FileReference::new(41, 9), instance: 5 },
        ];
        let bytes = encode(&entries);
        assert_eq!(bytes.len(), 0x20 + 0x28);
        let parsed = parse_attribute_list(&bytes).unwrap();
        assert_eq!(encode(&parsed), bytes);
        assert_eq!(parsed[1].name, entries[1].name);
        assert_eq!(parsed[1].record, entries[1].record);
    }
}
