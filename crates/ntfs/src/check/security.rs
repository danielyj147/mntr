use std::collections::HashSet;

use crate::Volume;
use crate::check::records::Scan;
use crate::check::report::{Report, Severity};
use crate::directory::Index;
use crate::error::Result;
use crate::mft::well_known;

pub fn verify(volume: &Volume, scan: &Scan, report: &mut Report) -> Result<()> {
    let secure = volume.inode(well_known::SECURE)?;
    let sii: Vec<u16> = "$SII".encode_utf16().collect();
    let known: HashSet<u32> = Index::load(&secure, &sii)?.raw_entries(volume)?.iter().filter_map(|entry| entry.key.get(0..4).map(|k| u32::from_le_bytes(k.try_into().unwrap()))).collect();
    report.count("security descriptors indexed", known.len() as u64);
    for &(record, id) in &scan.security_ids {
        if id != 0 && !known.contains(&id) {
            report.add(Severity::Error, "security id", format!("record {record}: security id {id:#x} not in $Secure"));
        }
    }
    Ok(())
}
