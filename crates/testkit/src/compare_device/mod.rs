use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use ntfs::Volume;
use ntfs::data::Stream;
use ntfs::directory::Namespace;
use ntfs::disk::{Access, FileDevice};
use ntfs::mft::{AttributeType, FileReference};

const CHUNK: u64 = 256 * 1024;
const MAX_OFFSETS_PER_FILE: usize = 400;

struct Candidate {
    record: u64,
    path: PathBuf,
    size: u64,
    boundaries: Vec<u64>,
    fragmented_list: bool,
}

pub fn run(device: PathBuf, mount: PathBuf, random_sample: usize) -> Result<bool, Box<dyn std::error::Error>> {
    let started = Instant::now();
    let volume = Volume::open(Arc::new(FileDevice::open(&device, Access::ReadOnly)?))?;
    let candidates = collect(&volume, &mount)?;
    println!("files discovered            {}", candidates.len());

    let mut chosen: Vec<&Candidate> = candidates.iter().filter(|c| c.fragmented_list).collect();
    let mut by_runs: Vec<&Candidate> = candidates.iter().collect();
    by_runs.sort_by_key(|c| std::cmp::Reverse(c.boundaries.len()));
    chosen.extend(by_runs.into_iter().take(20));
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..random_sample {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        chosen.push(&candidates[(seed % candidates.len() as u64) as usize]);
    }
    chosen.sort_by_key(|c| c.record);
    chosen.dedup_by_key(|c| c.record);
    println!("files selected              {} ({} with attribute lists)", chosen.len(), chosen.iter().filter(|c| c.fragmented_list).count());

    let (mut compared_bytes, mut mismatches, mut unopenable, mut boundaries) = (0u64, 0usize, 0usize, 0usize);
    for candidate in &chosen {
        let inode = volume.inode(candidate.record)?;
        let file = match File::open(&candidate.path) {
            Ok(f) => f,
            Err(_) => {
                unopenable += 1;
                continue;
            }
        };
        for offset in offsets(candidate) {
            let length = CHUNK.min(candidate.size - offset) as usize;
            let mut ours = vec![0u8; length];
            let mut theirs = vec![0u8; length];
            let read = volume.read_data(&inode, &[], offset, &mut ours)?;
            file.read_exact_at(&mut theirs, offset)?;
            if read != length || ours != theirs {
                mismatches += 1;
                println!("MISMATCH record {} at offset {offset} ({length} bytes)", candidate.record);
            }
            compared_bytes += length as u64;
            boundaries += 1;
        }
    }
    println!("ranges compared             {boundaries}");
    println!("bytes compared              {compared_bytes}");
    println!("unopenable via mount        {unopenable}");
    println!("mismatches                  {mismatches}");
    println!("time                        {:.1}s", started.elapsed().as_secs_f64());
    Ok(mismatches == 0 && unopenable == 0)
}

fn offsets(candidate: &Candidate) -> Vec<u64> {
    if candidate.size == 0 {
        return Vec::new();
    }
    let last = candidate.size.saturating_sub(CHUNK);
    let mut out = vec![0, last];
    for &boundary in &candidate.boundaries {
        out.push(boundary.saturating_sub(CHUNK / 2).min(last));
    }
    out.sort_unstable();
    out.dedup();
    if out.len() > MAX_OFFSETS_PER_FILE {
        let step = out.len() / MAX_OFFSETS_PER_FILE + 1;
        out = out.into_iter().step_by(step).collect();
    }
    out
}

fn collect(volume: &Volume, mount: &Path) -> Result<Vec<Candidate>, Box<dyn std::error::Error>> {
    let mut out = Vec::new();
    let mut stack: Vec<(FileReference, PathBuf)> = vec![(volume.root()?.reference(), mount.to_path_buf())];
    let mut seen = std::collections::HashSet::new();
    while let Some((reference, path)) = stack.pop() {
        if !seen.insert(reference.record()) {
            continue;
        }
        let directory = volume.inode_by_reference(reference)?;
        for entry in volume.list(&directory)? {
            if entry.file_name.namespace == Namespace::Dos || entry.reference.record() < 24 {
                continue;
            }
            let child_path = path.join(entry.file_name.name_string());
            let inode = volume.inode_by_reference(entry.reference)?;
            if inode.is_directory() {
                stack.push((entry.reference, child_path));
                continue;
            }
            let Some(stream) = inode.stream(AttributeType::DATA, &[])? else { continue };
            let boundaries = match &stream {
                Stream::NonResident(layout) => layout.runs.iter().skip(1).map(|r| r.vcn * volume.cluster_size() as u64).filter(|&b| b < stream.size()).collect(),
                Stream::Resident(_) => Vec::new(),
            };
            out.push(Candidate { record: inode.number(), path: child_path, size: stream.size(), boundaries, fragmented_list: !inode.extensions.is_empty() });
        }
    }
    Ok(out)
}
