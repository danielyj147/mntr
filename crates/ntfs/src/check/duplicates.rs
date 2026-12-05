use std::collections::HashSet;

use crate::Volume;
use crate::check::records::NameFact;
use crate::check::report::{Repair, Report, Severity};
use crate::directory::FileName;
use crate::error::Result;
use crate::files::duplicated_of;
use crate::mft::{AttributeType, well_known};

pub struct IndexedName {
    pub directory: u64,
    pub record: u64,
    pub key: FileName,
}

pub fn system_directories(names: &[NameFact], directories: &[u64]) -> HashSet<u64> {
    let directories: HashSet<u64> = directories.iter().copied().collect();
    let mut system = HashSet::from([well_known::EXTEND]);
    loop {
        let before = system.len();
        for fact in names {
            if directories.contains(&fact.owner.record()) && system.contains(&fact.parent.record()) {
                system.insert(fact.owner.record());
            }
        }
        if system.len() == before {
            return system;
        }
    }
}

pub fn verify(volume: &Volume, names: &[IndexedName], system: &HashSet<u64>, report: &mut Report) -> Result<()> {
    for entry in names {
        let severity = if entry.record < well_known::FIRST_USER || system.contains(&entry.directory) { Severity::Note } else { Severity::Leak };
        let Ok(inode) = volume.inode(entry.record) else { continue };
        let Ok(expected) = duplicated_of(&inode) else { continue };
        let key = &entry.key;
        let fields: [(&'static str, bool); 8] = [
            ("duplicated created", key.created == expected.created),
            ("duplicated modified", key.modified == expected.modified),
            ("duplicated changed", key.changed == expected.changed),
            ("duplicated accessed", key.accessed == expected.accessed),
            ("duplicated data size", key.data_size == expected.data_size),
            ("duplicated allocated size", key.allocated_size == expected.allocated_size),
            ("duplicated attributes", key.attributes == expected.attributes),
            ("duplicated reparse or ea", key.reparse_tag == expected.reparse_or_ea),
        ];
        for (check, matches) in fields {
            if matches {
                continue;
            }
            let message = format!("directory record {} entry for record {}", entry.directory, entry.record);
            match severity {
                Severity::Leak => report.leak(check, message, Some(Repair::SyncDuplicated { record: entry.record })),
                _ => report.add(severity, check, message),
            }
        }
        report.count("duplicated info compared", 1);
    }
    Ok(())
}

pub fn verify_record_names(volume: &Volume, names: &[NameFact], system: &HashSet<u64>, report: &mut Report) {
    let mut by_owner: std::collections::HashMap<u64, Vec<&NameFact>> = std::collections::HashMap::new();
    for fact in names {
        by_owner.entry(fact.owner.record()).or_default().push(fact);
    }
    for (record, facts) in by_owner {
        if record < well_known::FIRST_USER || facts.iter().any(|f| system.contains(&f.parent.record())) {
            continue;
        }
        let Ok(inode) = volume.inode(record) else { continue };
        let Ok(expected) = duplicated_of(&inode) else { continue };
        let Ok(attributes) = inode.find(AttributeType::FILE_NAME, &[]) else { continue };
        for attribute in attributes {
            let Ok(name) = attribute.resident_value().and_then(FileName::parse) else { continue };
            report.count("record names compared", 1);
            let fields = [
                ("record name created", name.created != expected.created),
                ("record name modified", name.modified != expected.modified),
                ("record name changed", name.changed != expected.changed),
                ("record name accessed", name.accessed != expected.accessed),
                ("record name data size", name.data_size != expected.data_size),
                ("record name allocated size", name.allocated_size != expected.allocated_size),
                ("record name attributes", name.attributes != expected.attributes),
            ];
            for (check, stale) in fields {
                if stale {
                    report.leak(check, format!("record {record} carries a stale {check}"), Some(Repair::SyncDuplicated { record }));
                }
            }
        }
    }
}
