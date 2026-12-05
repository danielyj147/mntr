use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use mntr_fs::{Filesystem, Mode, Pacing, Warmed};
use ntfs::disk::{Access, BlockDevice, FileDevice};

struct Counting {
    inner: FileDevice,
    read: AtomicU64,
}

impl BlockDevice for Counting {
    fn block_size(&self) -> u64 {
        self.inner.block_size()
    }

    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.read.fetch_add(buf.len() as u64, Ordering::SeqCst);
        self.inner.read_blocks(offset, buf)
    }

    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        self.inner.write_blocks(offset, buf)
    }

    fn flush(&self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn warm(fixture: &Path, budget: u64, stop: bool) -> Result<(Warmed, u64), Box<dyn std::error::Error>> {
    let device = Arc::new(Counting { inner: FileDevice::open(fixture, Access::ReadOnly)?, read: AtomicU64::new(0) });
    let (fs, _) = Filesystem::mount(device.clone(), Mode::ReadOnly)?;
    let before = device.read.load(Ordering::SeqCst);
    let idle = || false;
    let stopping = || stop;
    let warmed = fs.warm_metadata(&Pacing { budget, busy: &idle, stop: &stopping })?;
    Ok((warmed, device.read.load(Ordering::SeqCst) - before))
}

pub fn run(fixture: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    const SLACK: u64 = 256 * 1024;
    let (full, full_read) = warm(&fixture, u64::MAX, false)?;
    let tight_budget = full.record_bytes / 4;
    let (tight, tight_read) = warm(&fixture, tight_budget, false)?;
    let (stopped, stopped_read) = warm(&fixture, u64::MAX, true)?;
    println!("full:  read {full_read} bytes, {full:?}\ntight: budget {tight_budget}, read {tight_read} bytes, {tight:?}\nstop:  read {stopped_read} bytes");
    let checks = [
        ("unlimited budget warms everything", full.complete && full.folders > 0 && full.swept_bytes > 0),
        ("a budget far below the records reads at most the budget from the device", tight_read <= tight_budget + SLACK),
        ("and reports that it did not finish", !tight.complete && !tight.interrupted),
        ("and still warms the first folder indexes", tight.folders > 0 && tight.swept_bytes > 0),
        ("records take at most half the budget", tight.record_bytes <= tight_budget / 2),
        ("a stop request ends it at once without reading", stopped.interrupted && stopped.records == 0 && stopped_read <= SLACK),
    ];
    for (label, passed) in &checks {
        println!("{}  {label}", if *passed { "ok  " } else { "FAIL" });
    }
    Ok(checks.iter().all(|(_, passed)| *passed))
}
