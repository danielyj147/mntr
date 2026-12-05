use std::collections::HashSet;
use std::fmt;

use mntr_fs::{Filesystem, FsError, FsResult, ItemId, Kind, XattrPolicy};

use crate::appledouble;

const PREFIX: &str = "._";
const FINDER_INFO: &str = "com.apple.FinderInfo";
const RESOURCE_FORK: &str = "com.apple.ResourceFork";
const LARGEST_SIDECAR: u64 = 16 << 20;
const PAGE: usize = 1024;
const SKIPPED_FOLDERS: [&str; 7] = ["System Volume Information", "$RECYCLE.BIN", ".Trashes", ".Spotlight-V100", ".fseventsd", ".TemporaryItems", ".DocumentRevisions-V100"];
const SYNC_EVERY: usize = 256;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub folders: usize,
    pub merged: usize,
    pub attributes_added: usize,
    pub attributes_already_present: usize,
    pub orphans: usize,
    pub malformed: usize,
    pub conflicts: usize,
    pub no_room: usize,
    pub failed: usize,
    pub stopped_early: bool,
    pub merged_into: Vec<(ItemId, ItemId)>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} folder(s): merged and removed {} '._' file(s), added {} attribute(s), {} were already there; left alone: {} orphan(s), {} not fully understood, {} that disagree with the file's own attributes, {} whose file's NTFS record is full; {} failure(s){}",
            self.folders,
            self.merged,
            self.attributes_added,
            self.attributes_already_present,
            self.orphans,
            self.malformed,
            self.conflicts,
            self.no_room,
            self.failed,
            if self.stopped_early { "; stopped early because the volume is being unmounted" } else { "" }
        )
    }
}

fn entries(fs: &Filesystem, directory: ItemId) -> FsResult<Vec<mntr_fs::Entry>> {
    let mut all = Vec::new();
    loop {
        let after = all.last().map(|e: &mntr_fs::Entry| e.name.clone());
        let (page, _) = fs.read_directory_after(directory, after.as_deref(), PAGE)?;
        let done = page.len() < PAGE;
        all.extend(page);
        if done {
            return Ok(all);
        }
    }
}

fn read_all(fs: &Filesystem, id: ItemId, size: u64) -> FsResult<Vec<u8>> {
    let mut bytes = vec![0u8; size as usize];
    let mut at = 0;
    while at < bytes.len() {
        let got = fs.read(id, at as u64, &mut bytes[at..])?;
        if got == 0 {
            break;
        }
        at += got;
    }
    bytes.truncate(at);
    Ok(bytes)
}

fn absorb(fs: &Filesystem, directory: ItemId, sidecar: &mntr_fs::Entry, sibling: ItemId, report: &mut Report) -> FsResult<()> {
    let size = fs.attributes(sidecar.id)?.size;
    if size > LARGEST_SIDECAR {
        report.malformed += 1;
        return Ok(());
    }
    let Ok(contents) = appledouble::decode_complete(&read_all(fs, sidecar.id, size)?) else {
        report.malformed += 1;
        return Ok(());
    };
    let mut wanted: Vec<(String, Vec<u8>)> = contents.attributes;
    if let Some(info) = contents.finder_info {
        wanted.push((FINDER_INFO.into(), info.to_vec()));
    }
    if let Some(fork) = contents.resource_fork {
        wanted.push((RESOURCE_FORK.into(), fork));
    }
    let present: HashSet<String> = fs.xattr_names(sibling)?.into_iter().collect();
    let (already, missing): (Vec<_>, Vec<_>) = wanted.iter().partition(|(name, _)| present.contains(name));
    if already.iter().any(|(name, value)| fs.xattr(sibling, name).ok().as_ref() != Some(value)) {
        report.conflicts += 1;
        return Ok(());
    }
    for (written, (name, value)) in missing.iter().enumerate() {
        match fs.set_xattr(sibling, name, value, XattrPolicy::CreateOnly) {
            Ok(()) => {}
            Err(FsError::NoSpace(_)) => {
                for (name, _) in &missing[..written] {
                    fs.remove_xattr(sibling, name)?;
                }
                report.no_room += 1;
                return Ok(());
            }
            Err(e) => return Err(e),
        }
    }
    if wanted.iter().any(|(name, value)| fs.xattr(sibling, name).ok().as_ref() != Some(value)) {
        report.failed += 1;
        return Ok(());
    }
    report.attributes_already_present += already.len();
    report.attributes_added += missing.len();
    fs.remove(directory, &sidecar.name)?;
    report.merged += 1;
    report.merged_into.push((sidecar.id, sibling));
    Ok(())
}

pub fn clean(fs: &Filesystem, directory: ItemId, recursive: bool, stop: &dyn Fn() -> bool, report: &mut Report) -> FsResult<()> {
    report.folders += 1;
    for entry in entries(fs, directory)? {
        if stop() {
            report.stopped_early = true;
            return Ok(());
        }
        match entry.kind {
            Kind::Directory if recursive && !SKIPPED_FOLDERS.contains(&entry.name.as_str()) => clean(fs, entry.id, true, stop, report)?,
            Kind::Directory => {}
            Kind::File => {
                let Some(sibling_name) = entry.name.strip_prefix(PREFIX).filter(|rest| !rest.is_empty()) else { continue };
                match fs.lookup(directory, sibling_name) {
                    Ok(sibling) => {
                        if absorb(fs, directory, &entry, sibling.id, report).is_err() {
                            report.failed += 1;
                        }
                        if report.merged % SYNC_EVERY == SYNC_EVERY - 1 {
                            fs.sync()?;
                        }
                    }
                    Err(FsError::NotFound) => report.orphans += 1,
                    Err(_) => report.failed += 1,
                }
            }
        }
        if report.stopped_early {
            break;
        }
    }
    fs.sync()
}
