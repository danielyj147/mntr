use std::collections::{HashMap, HashSet};

use crate::Volume;
use crate::check::records::Scan;
use crate::check::report::{Report, Severity};
use crate::disk::{le16, le32, read_utf16};
use crate::mft::FileRecord;

pub fn inspect(volume: &Volume, record: &FileRecord, report: &mut Report) {
    let number = record.number;
    let bytes = record.bytes();
    let used = le32(bytes, 0x18).unwrap_or(0) as usize;
    let allocated = le32(bytes, 0x1C).unwrap_or(0) as u64;
    if allocated != volume.record_size() {
        report.add(Severity::Error, "record allocated size", format!("record {number}: allocated {allocated}, volume records are {}", volume.record_size()));
    }
    let mut offset = le16(bytes, 0x14).unwrap_or(0) as usize;
    let mut instances = HashSet::new();
    let mut highest_instance = None;
    let mut previous: Option<(u32, Vec<u16>)> = None;
    while let (Ok(kind), Ok(length)) = (le32(bytes, offset), le32(bytes, offset + 4)) {
        if kind == 0xFFFF_FFFF || length == 0 {
            break;
        }
        let instance = le16(bytes, offset + 0x0E).unwrap_or(0);
        if !instances.insert(instance) {
            report.add(Severity::Error, "attribute instance", format!("record {number}: instance {instance} used twice"));
        }
        highest_instance = highest_instance.max(Some(instance));
        let name_length = bytes.get(offset + 9).copied().unwrap_or(0) as usize;
        let name_offset = le16(bytes, offset + 10).unwrap_or(0) as usize;
        let name = read_utf16(bytes, offset + name_offset, name_length).unwrap_or_default();
        if let Some((previous_kind, previous_name)) = &previous {
            if kind < *previous_kind {
                report.add(Severity::Error, "attribute order", format!("record {number}: type {kind:#x} after {previous_kind:#x}"));
            } else if kind == *previous_kind && volume.upcase.collate(&name, previous_name) == std::cmp::Ordering::Less {
                report.add(Severity::Error, "attribute order", format!("record {number}: type {kind:#x} names out of order"));
            }
        }
        previous = Some((kind, name));
        offset += length as usize;
    }
    if offset + 8 != used {
        report.add(Severity::Error, "bytes in use", format!("record {number}: end marker at {offset} but {used} bytes in use"));
    }
    let next_instance = le16(bytes, 0x28).unwrap_or(0);
    if highest_instance.is_some_and(|h| h >= next_instance) {
        report.add(Severity::Error, "next instance", format!("record {number}: next instance {next_instance} not above {}", highest_instance.unwrap()));
    }
}

pub fn verify_link_counts(scan: &Scan, report: &mut Report) {
    let mut names: HashMap<u64, u16> = HashMap::new();
    for fact in &scan.names {
        *names.entry(fact.owner.record()).or_default() += 1;
    }
    for (&record, &stored) in &scan.link_counts {
        let found = names.get(&record).copied().unwrap_or(0);
        if stored != found {
            report.add(Severity::Error, "link count", format!("record {record}: link count {stored} but {found} names"));
        }
    }
}
