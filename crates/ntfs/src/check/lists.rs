use std::collections::HashSet;

use crate::Volume;
use crate::attribute_list::{ENTRY_NAME_OFFSET, entry_length, order, spans};
use crate::check::records::Scan;
use crate::check::report::{Report, Severity};
use crate::error::Result;
use crate::mft::{AttributeType, FileReference, parse_attribute_list};
use crate::volume::Inode;

pub fn verify(volume: &Volume, scan: &Scan, report: &mut Report) -> Result<HashSet<FileReference>> {
    let mut claimed = HashSet::new();
    for &number in &scan.listed {
        let inode = match volume.inode(number) {
            Ok(inode) => inode,
            Err(e) => {
                report.add(Severity::Error, "attribute list", format!("record {number}: {e}"));
                continue;
            }
        };
        let value = volume.read_stream(&inode, AttributeType::ATTRIBUTE_LIST, &[])?;
        let entries = match parse_attribute_list(&value) {
            Ok(entries) => entries,
            Err(e) => {
                report.add(Severity::Error, "attribute list", format!("record {number}: {e}"));
                continue;
            }
        };
        report.count("attribute lists", 1);
        verify_stream_mappings(volume, &inode, report);
        claimed.extend(entries.iter().filter(|e| e.record.record() != number).map(|e| e.record));
        let spans = spans(&value);
        let canonical = spans.len() == entries.len()
            && spans.last().is_none_or(|&(_, end)| end == value.len())
            && entries.iter().zip(&spans).all(|(e, &(start, end))| end - start == entry_length(e.name.len()) && value[start + 7] as usize == ENTRY_NAME_OFFSET);
        if !canonical {
            report.add(Severity::Error, "attribute list", format!("record {number}: list entries are not laid out as Windows writes them"));
        }
        if entries.windows(2).any(|w| order(&volume.upcase, &w[0], &w[1]).is_gt()) {
            report.add(Severity::Error, "attribute list", format!("record {number}: entries out of order"));
        }
        for entry in &entries {
            let found = inode.records().any(|r| {
                r.number == entry.record.record()
                    && r.sequence() == entry.record.sequence()
                    && r.attributes().flatten().any(|a| a.instance() == entry.instance && a.kind() == entry.kind && a.name_units() == entry.name)
            });
            if !found {
                report.add(
                    Severity::Error,
                    "attribute list",
                    format!("record {number}: entry {} instance {} in record {} resolves to nothing", entry.kind.label(), entry.instance, entry.record.record()),
                );
            }
        }
        for record in inode.records() {
            for attribute in record.attributes().flatten() {
                if attribute.kind() == AttributeType::ATTRIBUTE_LIST {
                    continue;
                }
                let listed = entries.iter().filter(|e| e.record.record() == record.number && e.instance == attribute.instance() && e.kind == attribute.kind()).count();
                if listed != 1 {
                    report.add(
                        Severity::Error,
                        "attribute list",
                        format!("record {number}: {} instance {} in record {} listed {listed} times", attribute.kind().label(), attribute.instance(), record.number),
                    );
                }
            }
        }
    }
    Ok(claimed)
}

type StreamKey = (u32, Vec<u16>);
type Mapping = (Vec<(u64, u64)>, Option<u64>);

fn verify_stream_mappings(volume: &Volume, inode: &Inode, report: &mut Report) {
    let cluster = volume.cluster_size() as u64;
    let mut streams: std::collections::BTreeMap<StreamKey, Mapping> = std::collections::BTreeMap::new();
    for record in inode.records() {
        for attribute in record.attributes().flatten() {
            if attribute.is_resident() || attribute.kind() == AttributeType::ATTRIBUTE_LIST {
                continue;
            }
            let Ok(extent) = attribute.non_resident() else { continue };
            let stream = streams.entry((attribute.kind().0, attribute.name_units())).or_insert((Vec::new(), None));
            stream.0.push((extent.lowest_vcn, extent.highest_vcn.wrapping_add(1)));
            if extent.lowest_vcn == 0 {
                stream.1 = Some(extent.allocated_size);
            }
        }
    }
    for ((kind, name), (mut pieces, allocated)) in streams {
        pieces.sort_unstable();
        let mut mapped_end = 0;
        for &(lowest, end) in &pieces {
            if lowest != mapped_end {
                let label = AttributeType(kind).label();
                report.add(Severity::Error, "stream mapping", format!("record {} {label}: a piece starts at vcn {lowest} where vcn {mapped_end} was expected", inode.number()));
                break;
            }
            mapped_end = end.max(lowest);
        }
        if let Some(allocated) = allocated {
            crate::check::records::verify_mapping(report, inode.number(), AttributeType(kind), &name, mapped_end * cluster, allocated);
        }
    }
}
