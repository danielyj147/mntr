use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use mntr_fs::{Filesystem, Kind, Mode};
use ntfs::Volume;
use ntfs::check::check;
use ntfs::data::Stream;
use ntfs::disk::{Access, FileDevice};
use ntfs::mft::{AttributeType, FileReference};

const CHUNK: usize = 1 << 20;

pub fn run(fixture: PathBuf, mebibytes: usize, step: Option<usize>) -> Result<bool, Box<dyn std::error::Error>> {
    let image = PathBuf::from(format!("target/scratch/frag-probe-{}.img", std::process::id()));
    Command::new("cp").arg("-c").arg(&fixture).arg(&image).status()?;
    let baseline = check(&Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?)?;
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::WriteImage)?), Mode::ReadWrite)?;
    let file = fs.create(fs.root()?, "mntr-frag-probe.bin", Kind::File)?;
    let chunk: Vec<u8> = (0..CHUNK).map(|i| (i % 251) as u8).collect();
    let started = Instant::now();
    let mut outcome = Ok(());
    let mut reached = 0;
    while reached < mebibytes {
        let next = (reached + step.unwrap_or(1)).min(mebibytes);
        let result = match step {
            None => fs.write(file.id, (reached * CHUNK) as u64, &chunk),
            Some(_) => fs.truncate(file.id, (next * CHUNK) as u64),
        };
        if let Err(e) = result {
            outcome = Err(format!("growing past MiB {reached} failed: {e}"));
            break;
        }
        reached = next;
    }
    let elapsed = started.elapsed().as_secs_f64();
    fs.unmount()?;
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let inode = volume.inode_by_reference(FileReference(file.id.0))?;
    let lengths: Vec<u64> = match inode.stream(AttributeType::DATA, &[])? {
        Some(Stream::NonResident(layout)) => layout.runs.iter().map(|r| r.length * volume.cluster_size() as u64).collect(),
        _ => Vec::new(),
    };
    let runs = lengths.len();
    for (label, low, high) in [("< 16 MiB", 0u64, 16u64 << 20), ("16 MiB - 256 MiB", 16 << 20, 256 << 20), ("256 MiB - 1 GiB", 256 << 20, 1 << 30), (">= 1 GiB", 1 << 30, u64::MAX)] {
        let picked: Vec<u64> = lengths.iter().copied().filter(|&l| l >= low && l < high).collect();
        println!("  runs {label:<17} {:>4}  ({} MiB)", picked.len(), picked.iter().sum::<u64>() >> 20);
    }
    let fresh = check(&volume)?.findings_absent_from(&baseline).len();
    println!(
        "grew to {reached} MiB in {elapsed:.1}s: {runs} runs, record free {} bytes, new findings {fresh}, peak memory {} MiB, outcome {outcome:?}",
        inode.base.free_bytes(),
        crate::watchdog::peak_resident_mib()
    );
    let _ = std::fs::remove_file(&image);
    Ok(outcome.is_ok() && fresh == 0)
}
