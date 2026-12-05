use std::cmp::Ordering;
use std::collections::HashSet;

use crate::Volume;
use crate::check::bitmap::Bits;
use crate::check::duplicates::{self, IndexedName};
use crate::check::records::{NameFact, Scan};
use crate::check::report::{Repair, Report, Severity};
use crate::directory::{FileName, Index, IndexNode, Namespace};
use crate::error::{Error, Result};
use crate::mft::{AttributeType, well_known};

type NameKey = (u64, u64, Vec<u16>, Namespace);

struct Walk<'a> {
    volume: &'a Volume,
    scan: &'a Scan,
    index: &'a Index,
    directory: u64,
    child_bitmap: Option<Bits>,
    leaf_depth: Option<usize>,
    visited: HashSet<u64>,
    indexed: &'a mut HashSet<NameKey>,
    names: &'a mut Vec<IndexedName>,
}

pub fn verify(volume: &Volume, scan: &Scan, report: &mut Report) -> Result<()> {
    let mut indexed = HashSet::new();
    let mut names = Vec::new();
    let i30: Vec<u16> = "$I30".encode_utf16().collect();
    for &directory in &scan.directories {
        let inode = match volume.inode(directory) {
            Ok(i) => i,
            Err(e) => {
                report.add(Severity::Error, "directory load", format!("directory record {directory}: {e}"));
                continue;
            }
        };
        let index = match volume.directory(&inode) {
            Ok(i) => i,
            Err(Error::NotADirectory) => continue,
            Err(e) => {
                report.add(Severity::Error, "directory index", format!("directory record {directory}: {e}"));
                continue;
            }
        };
        let child_bitmap = match inode.stream(AttributeType::BITMAP, &i30)? {
            Some(stream) => {
                let raw = stream.read_all(&volume.disk, volume.cluster_size())?;
                Some(Bits::from_bytes(&raw, raw.len() as u64 * 8))
            }
            None => None,
        };
        let mut walk = Walk { volume, scan, index: &index, directory, child_bitmap, leaf_depth: None, visited: HashSet::new(), indexed: &mut indexed, names: &mut names };
        let root = index.root.clone();
        walk.node(&root, 0, None, None, report);
        report.count("directories verified", 1);
        if let Some(bitmap) = &walk.child_bitmap {
            let vcn_size = index.vcn_size(volume);
            let per_block = (index.block_size as u64 / vcn_size).max(1);
            for bit in 0..bitmap.len() {
                if bitmap.get(bit) && !walk.visited.contains(&(bit * per_block)) {
                    report.leak("index blocks", format!("directory record {directory}: index block {bit} allocated but unreachable"), Some(Repair::ReleaseIndexBlock { directory, bit }));
                }
            }
        }
    }
    let mut unindexed: std::collections::BTreeMap<u64, Vec<&NameFact>> = std::collections::BTreeMap::new();
    let mut name_counts: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    for fact in &scan.names {
        *name_counts.entry(fact.owner.record()).or_default() += 1;
        let key = (fact.parent.record(), fact.owner.record(), fact.name.clone(), fact.namespace);
        if !indexed.contains(&key) {
            unindexed.entry(fact.owner.record()).or_default().push(fact);
        }
    }
    for (record, facts) in unindexed {
        let orphan = facts.len() == name_counts[&record] && record >= well_known::FIRST_USER;
        for fact in facts {
            let repair = if orphan { Repair::Orphan { record } } else { Repair::DropName { record, parent: fact.parent.record(), name: fact.name.clone() } };
            report.leak("unindexed name", format!("record {record} has a {:?} name not present in directory record {}", fact.namespace, fact.parent.record()), Some(repair));
        }
    }
    let owned: HashSet<NameKey> = scan.names.iter().map(|f| (f.parent.record(), f.owner.record(), f.name.clone(), f.namespace)).collect();
    for key in indexed.difference(&owned) {
        report.add(Severity::Error, "dangling index entry", format!("directory record {} lists record {} under a name that record does not carry", key.0, key.1));
    }
    let system = duplicates::system_directories(&scan.names, &scan.directories);
    duplicates::verify_record_names(volume, &scan.names, &system, report);
    duplicates::verify(volume, &names, &system, report)
}

impl Walk<'_> {
    fn node(&mut self, node: &IndexNode, depth: usize, low: Option<Vec<u16>>, high: Option<Vec<u16>>, report: &mut Report) {
        if depth > 32 {
            report.add(Severity::Error, "index depth", format!("directory record {}: index deeper than 32", self.directory));
            return;
        }
        let mut previous = low.clone();
        let entries = node.entries.clone();
        for entry in &entries {
            let key = if entry.is_last() {
                None
            } else {
                match FileName::parse(&entry.key) {
                    Ok(name) => Some(name),
                    Err(e) => {
                        report.add(Severity::Error, "index key", format!("directory record {}: {e}", self.directory));
                        return;
                    }
                }
            };
            if let Some(vcn) = entry.child_vcn {
                self.child(vcn, depth, previous.clone(), key.as_ref().map(|k| k.name.clone()).or(high.clone()), report);
            } else if node.has_children {
                report.add(Severity::Error, "index shape", format!("directory record {}: entry without child in internal node", self.directory));
            }
            let Some(key) = key else { break };
            self.entry(entry.reference.record(), entry.reference.sequence(), &key, previous.as_deref(), high.as_deref(), report);
            previous = Some(key.name.clone());
        }
        if !node.has_children && depth > 0 && node.entries.iter().all(|e| e.is_last()) {
            report.add(Severity::Leak, "empty index leaf", format!("directory record {}: empty leaf block at depth {depth}", self.directory));
        }
        if !node.has_children {
            match self.leaf_depth {
                None => self.leaf_depth = Some(depth),
                Some(d) if d != depth => {
                    report.add(Severity::Error, "index balance", format!("directory record {}: leaves at depths {d} and {depth}", self.directory));
                }
                _ => {}
            }
        }
    }

    fn child(&mut self, vcn: u64, depth: usize, low: Option<Vec<u16>>, high: Option<Vec<u16>>, report: &mut Report) {
        if !self.visited.insert(vcn) {
            report.add(Severity::Error, "index cycle", format!("directory record {}: block vcn {vcn} reached twice", self.directory));
            return;
        }
        let per_block = (self.index.block_size as u64 / self.index.vcn_size(self.volume)).max(1);
        if let Some(bitmap) = &self.child_bitmap
            && !bitmap.get(vcn / per_block)
        {
            report.add(Severity::Error, "index bitmap", format!("directory record {}: block vcn {vcn} in use but free in $I30 bitmap", self.directory));
        }
        match self.index.read_block(self.volume, vcn) {
            Ok(child) => self.node(&child, depth + 1, low, high, report),
            Err(e) => report.add(Severity::Error, "index block", format!("directory record {}: block vcn {vcn}: {e}", self.directory)),
        }
    }

    fn entry(&mut self, record: u64, sequence: u16, key: &FileName, low: Option<&[u16]>, high: Option<&[u16]>, report: &mut Report) {
        let upcase = &self.volume.upcase;
        if low.is_some_and(|l| upcase.collate(l, &key.name) != Ordering::Less) {
            report.add(Severity::Error, "index order", format!("directory record {}: entry for record {record} out of order", self.directory));
        }
        if high.is_some_and(|h| upcase.collate(&key.name, h) != Ordering::Less) {
            report.add(Severity::Error, "index order", format!("directory record {}: entry for record {record} exceeds parent separator", self.directory));
        }
        if key.parent.record() != self.directory {
            report.add(Severity::Error, "index parent", format!("directory record {}: entry for record {record} names parent {}", self.directory, key.parent.record()));
        }
        if !self.scan.in_use.get(record) {
            report.add(Severity::Error, "index target", format!("directory record {}: entry points to free record {record}", self.directory));
        } else if self.scan.sequences.get(&record).is_some_and(|&s| s != sequence) {
            report.add(Severity::Error, "index sequence", format!("directory record {}: entry for record {record} has stale sequence {sequence}", self.directory));
        }
        self.indexed.insert((self.directory, record, key.name.clone(), key.namespace));
        self.names.push(IndexedName { directory: self.directory, record, key: key.clone() });
        report.count("index entries", 1);
    }
}
