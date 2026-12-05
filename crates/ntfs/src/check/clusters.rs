use crate::Volume;
use crate::check::bitmap::Bits;
use crate::check::records::Scan;
use crate::check::report::{Repair, Report, Severity};
use crate::error::Result;
use crate::mft::{AttributeType, well_known};

pub fn verify(volume: &Volume, scan: &Scan, report: &mut Report) -> Result<()> {
    let bitmap_file = volume.inode(well_known::BITMAP)?;
    let raw = volume.read_stream(&bitmap_file, AttributeType::DATA, &[])?;
    let total = volume.boot.total_clusters();
    if (raw.len() as u64) * 8 < total {
        report.add(Severity::Error, "cluster bitmap", format!("$Bitmap covers {} clusters of {total}", raw.len() * 8));
    }
    let bitmap = Bits::from_bytes(&raw, total);
    let mut unmarked = 0u64;
    let mut leaked = 0u64;
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for (cluster, used) in scan.used_clusters.differences(&bitmap) {
        if scan.orphan_clusters.get(cluster) {
            continue;
        }
        if used {
            unmarked += 1;
            report.add(Severity::Error, "cluster bitmap", format!("cluster {cluster} in use but free in $Bitmap"));
            continue;
        }
        leaked += 1;
        match runs.last_mut() {
            Some((lcn, length)) if *lcn + *length == cluster => *length += 1,
            _ => runs.push((cluster, 1)),
        }
    }
    for (lcn, length) in runs {
        report.leak("cluster leaks", format!("clusters {lcn}..{} marked in $Bitmap but owned by no attribute", lcn + length), Some(Repair::FreeClusters { lcn, length }));
    }
    for orphan in &scan.orphans {
        let mut held = Vec::new();
        for &(lcn, length) in &orphan.unclaimed {
            for cluster in lcn..lcn + length {
                if !bitmap.get(cluster) {
                    continue;
                }
                match held.last_mut() {
                    Some((start, run)) if *start + *run == cluster => *run += 1,
                    _ => held.push((cluster, 1)),
                }
            }
        }
        report.leak(
            "orphan extension",
            format!("extension record {} is not listed by its base record {}", orphan.record, orphan.base),
            Some(Repair::ReleaseExtension { record: orphan.record, clusters: held }),
        );
    }
    report.count("clusters in use but free", unmarked);
    report.count("clusters leaked", leaked);
    Ok(())
}
