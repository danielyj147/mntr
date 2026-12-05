use std::collections::{HashMap, HashSet};

use crate::Volume;
use crate::check::bitmap::Bits;
use crate::check::headers;
use crate::check::report::{Repair, Report, Severity};
use crate::directory::{FileName, Namespace};
use crate::disk::{le16, le32};
use crate::error::Result;
use crate::mft::{AttributeType, FileRecord, FileReference, StandardInformation, well_known};

pub struct NameFact {
    pub owner: FileReference,
    pub parent: FileReference,
    pub name: Vec<u16>,
    pub namespace: Namespace,
}

pub struct Scan {
    pub in_use: Bits,
    pub used_clusters: Bits,
    pub names: Vec<NameFact>,
    pub directories: Vec<u64>,
    pub sequences: HashMap<u64, u16>,
    pub link_counts: HashMap<u64, u16>,
    pub security_ids: Vec<(u64, u32)>,
    pub listed: Vec<u64>,
    pub extensions: Vec<(u64, FileReference)>,
    pub extension_runs: Vec<ExtensionRuns>,
    pub orphans: Vec<Orphan>,
    pub orphan_clusters: Bits,
}

pub struct ExtensionRuns {
    pub record: u64,
    pub label: String,
    pub runs: Vec<(u64, u64)>,
}

pub struct Orphan {
    pub record: u64,
    pub base: u64,
    pub unclaimed: Vec<(u64, u64)>,
}

const BATCH: usize = 4096;

pub fn scan(volume: &Volume, report: &mut Report) -> Result<Scan> {
    let total = volume.record_count();
    let mut scan = Scan {
        in_use: Bits::new(total),
        used_clusters: Bits::new(volume.boot.total_clusters()),
        names: Vec::new(),
        directories: Vec::new(),
        sequences: HashMap::new(),
        link_counts: HashMap::new(),
        security_ids: Vec::new(),
        listed: Vec::new(),
        extensions: Vec::new(),
        extension_runs: Vec::new(),
        orphans: Vec::new(),
        orphan_clusters: Bits::new(volume.boot.total_clusters()),
    };
    let size = volume.record_size() as usize;
    let mut buf = vec![0u8; size * BATCH];
    let mut first = 0u64;
    while first < total {
        let count = BATCH.min((total - first) as usize);
        let read = volume.read_records(first, &mut buf[..count * size])?;
        for (i, raw) in buf[..read].chunks_exact(size).enumerate() {
            let number = first + i as u64;
            report.count("records scanned", 1);
            if FileRecord::is_blank(raw) {
                continue;
            }
            let record = match FileRecord::parse(number, raw.to_vec()) {
                Ok(r) => r,
                Err(e) => {
                    report.add(Severity::Error, "record parse", format!("record {number}: {e}"));
                    continue;
                }
            };
            if !record.in_use() {
                continue;
            }
            scan.in_use.set(number);
            scan.sequences.insert(number, record.sequence());
            inspect(volume, &record, &mut scan, report);
        }
        first += count as u64;
    }
    report.count("records in use", scan.in_use_count());
    Ok(scan)
}

pub fn verify_mapping(report: &mut Report, record: u64, kind: AttributeType, name: &[u16], mapped: u64, allocated: u64) {
    if mapped < allocated {
        report.add(Severity::Error, "stream mapping", format!("record {record} {}: runs map {mapped} bytes but {allocated} are allocated", kind.label()));
    } else if mapped > allocated {
        report.leak(
            "stream mapping",
            format!("record {record} {}: runs map {mapped} bytes beyond the {allocated} allocated", kind.label()),
            Some(Repair::RaiseAllocated { record, kind: kind.0, name: name.to_vec() }),
        );
    }
}

fn claim(scan: &mut Scan, report: &mut Report, record: u64, label: &str, lcn: u64, length: u64) {
    let already = scan.used_clusters.count_set_in(lcn, length);
    if already > 0 {
        report.add(Severity::Error, "cross-linked clusters", format!("record {record} {label}: {already} clusters in lcn {lcn}+{length} already claimed"));
    }
    scan.used_clusters.set_range(lcn, length);
    report.count("clusters claimed", length);
}

pub fn claim_extensions(scan: &mut Scan, listed: &HashSet<FileReference>, report: &mut Report) {
    let bases: HashMap<u64, u64> = scan.extensions.iter().map(|&(number, base)| (number, base.record())).collect();
    let all = std::mem::take(&mut scan.extension_runs);
    let live: HashSet<u64> =
        scan.extensions.iter().map(|&(number, _)| number).filter(|&number| listed.contains(&FileReference::new(number, scan.sequences.get(&number).copied().unwrap_or(0)))).collect();
    for set in all.iter().filter(|set| live.contains(&set.record)) {
        for &(lcn, length) in &set.runs {
            claim(scan, report, set.record, &set.label, lcn, length);
        }
    }
    let mut orphans: Vec<u64> = scan.extensions.iter().map(|&(number, _)| number).filter(|n| !live.contains(n)).collect();
    orphans.sort_unstable();
    for number in orphans {
        let mut unclaimed: Vec<(u64, u64)> = Vec::new();
        for set in all.iter().filter(|set| set.record == number) {
            for &(lcn, length) in &set.runs {
                for cluster in lcn..lcn + length {
                    if scan.used_clusters.get(cluster) || scan.orphan_clusters.get(cluster) {
                        continue;
                    }
                    scan.orphan_clusters.set(cluster);
                    match unclaimed.last_mut() {
                        Some((start, run)) if *start + *run == cluster => *run += 1,
                        _ => unclaimed.push((cluster, 1)),
                    }
                }
            }
        }
        scan.orphans.push(Orphan { record: number, base: bases[&number], unclaimed });
    }
}

impl Scan {
    fn in_use_count(&self) -> u64 {
        self.in_use.count_set_in(0, self.in_use.len())
    }
}

fn inspect(volume: &Volume, record: &FileRecord, scan: &mut Scan, report: &mut Report) {
    let number = record.number;
    if le16(record.bytes(), 4).unwrap_or(0) >= 0x30
        && let Ok(stored) = le32(record.bytes(), 0x2C)
        && stored as u64 != number
    {
        report.add(Severity::Error, "record number", format!("record {number} stores number {stored}"));
    }
    headers::inspect(volume, record, report);
    let mut has_standard_information = false;
    let mut has_i30_root = false;
    let listed = record.attributes().flatten().any(|a| a.kind() == AttributeType::ATTRIBUTE_LIST);
    let cluster = volume.cluster_size() as u64;
    let attributes: Vec<_> = record.attributes().collect();
    for attribute in attributes {
        let attribute = match attribute {
            Ok(a) => a,
            Err(e) => {
                report.add(Severity::Error, "attribute parse", format!("record {number}: {e}"));
                return;
            }
        };
        match attribute.kind() {
            AttributeType::STANDARD_INFORMATION => {
                has_standard_information = true;
                match attribute.resident_value().and_then(StandardInformation::parse) {
                    Ok(si) => scan.security_ids.extend(si.security_id.map(|id| (number, id))),
                    Err(e) => report.add(Severity::Error, "standard information", format!("record {number}: {e}")),
                }
            }
            AttributeType::INDEX_ROOT if attribute.name() == "$I30" => has_i30_root = true,
            AttributeType::FILE_NAME => match attribute.resident_value().and_then(FileName::parse) {
                Ok(name) => {
                    scan.names.push(NameFact { owner: if record.is_extension() { record.base() } else { record.reference() }, parent: name.parent, name: name.name, namespace: name.namespace })
                }
                Err(e) => report.add(Severity::Error, "file name", format!("record {number}: {e}")),
            },
            _ => {}
        }
        if attribute.is_resident() {
            continue;
        }
        let extent = match attribute.non_resident() {
            Ok(n) => n,
            Err(e) => {
                report.add(Severity::Error, "runlist", format!("record {number} {}: {e}", attribute.kind().label()));
                continue;
            }
        };
        let mapped: u64 = extent.runs.iter().map(|r| r.length).sum();
        let span = extent.highest_vcn.wrapping_add(1).wrapping_sub(extent.lowest_vcn);
        if mapped != span && !(extent.runs.is_empty() && extent.highest_vcn == u64::MAX) {
            report.add(Severity::Error, "extent span", format!("record {number} {}: runs map {mapped} clusters for vcn span {span}", attribute.kind().label()));
        }
        if extent.lowest_vcn == 0 && !record.is_extension() && !listed {
            verify_mapping(report, number, attribute.kind(), &attribute.name_units(), extent.highest_vcn.wrapping_add(1) * cluster, extent.allocated_size);
        }
        if extent.lowest_vcn == 0 && (extent.data_size > extent.allocated_size || extent.initialized_size > extent.data_size) {
            report.add(
                Severity::Error,
                "attribute sizes",
                format!("record {number} {}: allocated {} data {} initialized {}", attribute.kind().label(), extent.allocated_size, extent.data_size, extent.initialized_size),
            );
        }
        let mut runs = Vec::new();
        for run in &extent.runs {
            let Some(lcn) = run.lcn else { continue };
            if lcn + run.length > scan.used_clusters.len() {
                report.add(Severity::Error, "run bounds", format!("record {number}: run at lcn {lcn}+{} beyond volume", run.length));
                continue;
            }
            runs.push((lcn, run.length));
        }
        if record.is_extension() {
            scan.extension_runs.push(ExtensionRuns { record: number, label: attribute.kind().label(), runs });
        } else {
            for (lcn, length) in runs {
                claim(scan, report, number, &attribute.kind().label(), lcn, length);
            }
        }
    }
    if record.is_extension() {
        report.count("extension records", 1);
        scan.extensions.push((number, record.base()));
        return;
    }
    report.count("base records", 1);
    scan.link_counts.insert(number, record.link_count());
    if record.attributes().flatten().any(|a| a.kind() == AttributeType::ATTRIBUTE_LIST) {
        scan.listed.push(number);
    }
    if !has_standard_information {
        report.add(Severity::Error, "standard information", format!("record {number} lacks $STANDARD_INFORMATION"));
    }
    if record.is_directory() {
        scan.directories.push(number);
        if !has_i30_root && !matches!(number, well_known::EXTEND) && lacks_i30_root_anywhere(volume, number) {
            report.add(Severity::Error, "directory index", format!("directory record {number} has no $I30 index root"));
        }
    }
}

fn lacks_i30_root_anywhere(volume: &Volume, number: u64) -> bool {
    match volume.inode(number) {
        Ok(inode) => !inode.has(AttributeType::INDEX_ROOT, &"$I30".encode_utf16().collect::<Vec<_>>()).unwrap_or(false),
        Err(_) => true,
    }
}

pub fn verify_mft_bitmap(volume: &Volume, scan: &Scan, report: &mut Report) -> Result<()> {
    let mft = volume.inode(well_known::MFT)?;
    let raw = volume.read_stream(&mft, AttributeType::BITMAP, &[])?;
    let bitmap = Bits::from_bytes(&raw, scan.in_use.len());
    for (record, in_use) in scan.in_use.differences(&bitmap) {
        if in_use {
            report.add(Severity::Error, "mft bitmap", format!("record {record} in use but free in $MFT bitmap"));
        } else if !(16..24).contains(&record) {
            report.leak("mft bitmap", format!("record {record} marked allocated but not in use"), Some(Repair::ClearRecordBit { record }));
        }
    }
    Ok(())
}

pub fn verify_mirror(volume: &Volume, report: &mut Report) -> Result<()> {
    let mirror = volume.inode(well_known::MFT_MIRROR)?;
    let raw = volume.read_stream(&mirror, AttributeType::DATA, &[])?;
    let size = volume.record_size() as usize;
    for (index, chunk) in raw.chunks_exact(size).enumerate() {
        let record = index as u64;
        let primary = volume.record(record)?;
        let stale = match FileRecord::parse(record, chunk.to_vec()) {
            Ok(mirrored) => mirrored.bytes() != primary.bytes(),
            Err(_) => true,
        };
        if stale {
            report.leak("mft mirror", format!("mirror record {index} differs from $MFT"), Some(Repair::SyncMirror { record }));
        }
    }
    report.count("mirror records compared", (raw.len() / size) as u64);
    Ok(())
}
