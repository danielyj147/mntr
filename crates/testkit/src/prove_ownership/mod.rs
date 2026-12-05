use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::check::{Report, Severity, check};
use ntfs::data::{Run, Stream, StreamLayout};
use ntfs::disk::{Access, FileDevice};
use ntfs::mft::{AttributeType, Extent, FileReference, RecordFlags, non_resident_attribute, well_known};

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

pub fn run(fixture: PathBuf) -> Outcome<bool> {
    let mut failures = Vec::new();
    for case in ["orphan-overlap", "mapped-beyond", "mapped-short"] {
        let image = PathBuf::from(format!("target/scratch/{case}-{}.img", std::process::id()));
        Command::new("cp").arg("-c").arg(&fixture).arg(&image).status()?;
        let verdict = prove(&image, case);
        let _ = std::fs::remove_file(&image);
        match verdict {
            Ok(lines) => lines.iter().for_each(|l| println!("{case:<15} {l}")),
            Err(e) => {
                println!("{case:<15} FAILED: {e}");
                failures.push(case);
            }
        }
    }
    println!("failures {}", failures.len());
    Ok(failures.is_empty())
}

fn open(image: &Path) -> Outcome<Volume> {
    Ok(Volume::open(Arc::new(FileDevice::open(image, Access::WriteImage)?))?)
}

fn prove(image: &Path, case: &str) -> Outcome<Vec<String>> {
    let volume = open(image)?;
    let baseline = check(&volume)?;
    let (number, layout) = multi_cluster_file(&volume)?;
    let reference = volume.inode(number)?.reference();
    let mut lines = vec![format!("target record {number}, {} clusters in {} runs", layout.cluster_count(), layout.runs.len())];
    match case {
        "orphan-overlap" => {
            let fresh = volume.transaction(|v| {
                let extra = v.allocate_clusters(1, None)?;
                let mut runs = layout.runs.clone();
                runs.push(Run { vcn: layout.cluster_count(), lcn: Some(extra[0].lcn), length: 1 });
                let mut orphan = v.allocate_record()?;
                orphan.set_base(reference);
                orphan.set_flags(RecordFlags::IN_USE);
                let extent = Extent { lowest_vcn: 0, runs: &runs, allocated_size: 0, data_size: 0, initialized_size: 0 };
                orphan.insert_attribute(&v.upcase, non_resident_attribute(AttributeType::DATA, &[], &extent))?;
                v.write_record(&orphan)?;
                Ok(extra[0].lcn)
            })?;
            volume.sync()?;
            let report = fresh_findings(&volume, &baseline)?;
            expect_no_errors(&report)?;
            let orphan = report.iter().find(|f| f.check == "orphan extension").ok_or("orphan extension not reported")?;
            let Some(ntfs::check::Repair::ReleaseExtension { clusters, .. }) = &orphan.repair else { return Err("orphan has no release repair".into()) };
            if clusters != &vec![(fresh, 1)] {
                return Err(format!("release would free {clusters:?}, expected only the unshared cluster {fresh}").into());
            }
            lines.push(format!("orphan reported as leak, release frees only {clusters:?}"));
        }
        "mapped-beyond" => {
            volume.transaction(|v| {
                let extra = v.allocate_clusters(1, None)?;
                let mut runs = layout.runs.clone();
                runs.push(Run { vcn: layout.cluster_count(), lcn: Some(extra[0].lcn), length: 1 });
                rewrite_data(v, number, &runs, &layout)
            })?;
            volume.sync()?;
            let report = fresh_findings(&volume, &baseline)?;
            expect_no_errors(&report)?;
            report
                .iter()
                .find(|f| f.check == "stream mapping" && matches!(f.repair, Some(ntfs::check::Repair::RaiseAllocated { .. })))
                .ok_or("mapping beyond allocation not reported as a raise leak")?;
            lines.push("mapping beyond allocation reported as leak with RaiseAllocated".into());
        }
        "mapped-short" => {
            volume.transaction(|v| {
                let mut runs = layout.runs.clone();
                runs.last_mut().unwrap().length -= 1;
                rewrite_data(v, number, &runs, &layout)
            })?;
            volume.sync()?;
            let report = fresh_findings(&volume, &baseline)?;
            report.iter().find(|f| f.severity == Severity::Error && f.check == "stream mapping").ok_or("short mapping not reported as error")?;
            lines.push("short mapping reported as error".into());
            return Ok(lines);
        }
        other => return Err(format!("unknown case {other}").into()),
    }
    let leaks: Vec<_> = check(&volume)?.findings_absent_from(&baseline).into_iter().cloned().collect();
    let repaired = volume.repair(leaks.iter())?;
    volume.sync()?;
    let after = fresh_findings(&open(image)?, &baseline)?;
    if !after.is_empty() {
        return Err(format!("after repair {} findings remain: {:?}", after.len(), after.iter().map(|f| &f.message).collect::<Vec<_>>()).into());
    }
    let survivor = open(image)?;
    let intact = survivor.inode_by_reference(FileReference(reference.0)).map(|i| i.base.in_use()).unwrap_or(false);
    if !intact {
        return Err("target file lost by repair".into());
    }
    lines.push(format!("repaired ({} applied), back to baseline, target intact", repaired.applied));
    Ok(lines)
}

fn rewrite_data(volume: &Volume, number: u64, runs: &[Run], layout: &StreamLayout) -> ntfs::Result<()> {
    let mut record = volume.inode(number)?.base;
    let slot = record.slot(AttributeType::DATA, &[])?.ok_or(ntfs::Error::NotFound)?;
    let extent = Extent { lowest_vcn: 0, runs, allocated_size: layout.allocated_size, data_size: layout.data_size, initialized_size: layout.initialized_size };
    record.replace_attribute(&slot, non_resident_attribute(AttributeType::DATA, &[], &extent))?;
    volume.write_record(&record)
}

fn fresh_findings(volume: &Volume, baseline: &Report) -> Outcome<Vec<ntfs::check::Finding>> {
    Ok(check(volume)?.findings_absent_from(baseline).into_iter().cloned().collect())
}

fn expect_no_errors(findings: &[ntfs::check::Finding]) -> Outcome<()> {
    match findings.iter().find(|f| f.severity == Severity::Error) {
        Some(error) => Err(format!("unexpected error [{}] {}", error.check, error.message).into()),
        None => Ok(()),
    }
}

fn multi_cluster_file(volume: &Volume) -> Outcome<(u64, StreamLayout)> {
    for number in well_known::FIRST_USER..volume.record_count() {
        let Ok(inode) = volume.inode(number) else { continue };
        if inode.is_directory() || !inode.extensions.is_empty() {
            continue;
        }
        if let Some(Stream::NonResident(layout)) = inode.stream(AttributeType::DATA, &[])? {
            let plain = layout.runs.iter().all(|r| r.lcn.is_some()) && !layout.compressed;
            if plain && layout.cluster_count() >= 2 && layout.data_size + volume.cluster_size() as u64 <= layout.allocated_size {
                return Ok((number, layout));
            }
            if plain && layout.cluster_count() >= 2 && layout.runs.last().is_some_and(|r| r.length >= 2) && layout.data_size <= layout.allocated_size - volume.cluster_size() as u64 {
                return Ok((number, layout));
            }
        }
    }
    for number in well_known::FIRST_USER..volume.record_count() {
        let Ok(inode) = volume.inode(number) else { continue };
        if inode.is_directory() || !inode.extensions.is_empty() {
            continue;
        }
        if let Some(Stream::NonResident(layout)) = inode.stream(AttributeType::DATA, &[])?
            && layout.runs.iter().all(|r| r.lcn.is_some())
            && !layout.compressed
            && layout.runs.last().is_some_and(|r| r.length >= 2)
        {
            return Ok((number, layout));
        }
    }
    Err("no plain multi-cluster file".into())
}
