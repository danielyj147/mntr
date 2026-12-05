mod bitmap;
mod clusters;
mod duplicates;
mod headers;
mod indexes;
mod layout;
mod lists;
mod records;
mod report;
mod security;

pub use report::{Finding, Repair, Report, Severity};

use crate::Volume;
use crate::error::Result;

pub fn check(volume: &Volume) -> Result<Report> {
    let mut report = Report::default();
    let mut scan = records::scan(volume, &mut report)?;
    let listed = lists::verify(volume, &scan, &mut report)?;
    records::claim_extensions(&mut scan, &listed, &mut report);
    clusters::verify(volume, &scan, &mut report)?;
    records::verify_mft_bitmap(volume, &scan, &mut report)?;
    records::verify_mirror(volume, &mut report)?;
    indexes::verify(volume, &scan, &mut report)?;
    headers::verify_link_counts(&scan, &mut report);
    security::verify(volume, &scan, &mut report)?;
    layout::verify(volume, &mut report)?;
    Ok(report)
}
