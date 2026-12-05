use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use ntfs::Volume;
use ntfs::disk::{Access, BlockDevice, FileDevice};
use ntfs::files::Kind;

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

struct Counting {
    inner: FileDevice,
    flushes: AtomicU64,
    writes: AtomicU64,
    written: AtomicU64,
}

impl BlockDevice for Counting {
    fn block_size(&self) -> u64 {
        self.inner.block_size()
    }
    fn size(&self) -> u64 {
        self.inner.size()
    }
    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.inner.read_blocks(offset, buf)
    }
    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        self.writes.fetch_add(1, Ordering::Relaxed);
        self.written.fetch_add(buf.len() as u64, Ordering::Relaxed);
        self.inner.write_blocks(offset, buf)
    }
    fn flush(&self) -> io::Result<()> {
        self.flushes.fetch_add(1, Ordering::Relaxed);
        self.inner.flush()
    }
}

impl Counting {
    fn take(&self) -> (u64, u64, u64) {
        (self.flushes.swap(0, Ordering::Relaxed), self.writes.swap(0, Ordering::Relaxed), self.written.swap(0, Ordering::Relaxed))
    }
}

fn report(label: &str, device: &Counting, started: Instant, units: u64, unit: &str, payload: u64) {
    let elapsed = started.elapsed().as_secs_f64();
    let (flushes, writes, written) = device.take();
    println!(
        "{label:<28} {elapsed:>7.2}s  {:>9.1} {unit}/s  {:>8.1} MB/s payload  {flushes:>6} flushes  {writes:>7} writes  {:>8.1} MB written",
        units as f64 / elapsed,
        payload as f64 / elapsed / 1e6,
        written as f64 / 1e6
    );
}

pub fn run(fixture: PathBuf, chunk_kb: usize) -> Outcome<bool> {
    let image = PathBuf::from("target/scratch/bench.img");
    let _ = std::fs::remove_file(&image);
    if !Command::new("cp").arg("-c").arg(&fixture).arg(&image).status()?.success() {
        return Err("clone failed".into());
    }
    let device = Arc::new(Counting { inner: FileDevice::open(&image, Access::WriteImage)?, flushes: AtomicU64::new(0), writes: AtomicU64::new(0), written: AtomicU64::new(0) });
    let volume = Volume::open(device.clone())?;
    if std::env::var("MNTR_UNBATCHED").is_ok() {
        volume.set_batch_limits(ntfs::transaction::BatchLimits { levels: 0, bytes: 0, age_seconds: 0.0 });
    }
    let root = volume.root()?.base.reference();
    let dir = volume.transaction(|v| v.create(root, "mntr-bench", Kind::Directory))?;

    let chunk = vec![0x5Au8; chunk_kb * 1024];
    let total: u64 = 256 * 1024 * 1024;
    let file = volume.transaction(|v| v.create(dir, "big.bin", Kind::File))?;
    device.take();
    let started = Instant::now();
    let mut offset = 0u64;
    while offset < total {
        volume.transaction(|v| v.write(file, offset, &chunk))?;
        offset += chunk.len() as u64;
    }
    volume.sync()?;
    report(&format!("sequential write {chunk_kb}K"), &device, started, total / chunk.len() as u64, "op", total);

    let started = Instant::now();
    offset = 0;
    while offset < total {
        volume.transaction(|v| v.write(file, offset, &chunk))?;
        offset += chunk.len() as u64;
    }
    volume.sync()?;
    report(&format!("overwrite {chunk_kb}K"), &device, started, total / chunk.len() as u64, "op", total);

    let small = vec![0x33u8; 4096];
    let count = 2000u64;
    let started = Instant::now();
    for i in 0..count {
        volume.transaction(|v| {
            let f = v.create(dir, &format!("small-{i:05}.txt"), Kind::File)?;
            v.write(f, 0, &small)
        })?;
    }
    volume.sync()?;
    report("create+write 4K files", &device, started, count, "file", count * 4096);

    let started = Instant::now();
    for i in 0..count {
        volume.transaction(|v| v.remove(dir, &format!("small-{i:05}.txt")))?;
    }
    volume.sync()?;
    report("remove files", &device, started, count, "file", 0);
    Ok(true)
}
