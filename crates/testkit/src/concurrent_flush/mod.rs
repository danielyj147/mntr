use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mntr_fs::{Durability, Filesystem, FsError, ItemId, Kind, Mode};
use ntfs::Volume;
use ntfs::check::check;
use ntfs::disk::{Access, FileDevice};

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

const WORKERS: u64 = 4;
const MODEL_BYTES_PER_WORKER: usize = 48 << 20;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit.max(1)
    }

    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }

    fn size(&mut self) -> usize {
        match self.below(10) {
            0..=4 => self.below(8 << 10) as usize,
            5..=7 => (64 << 10) + self.below(448 << 10) as usize,
            _ => (1 << 20) + self.below(3 << 20) as usize,
        }
    }
}

struct Worker {
    fs: Arc<Filesystem>,
    folder: ItemId,
    rng: Rng,
    files: BTreeMap<String, Vec<u8>>,
    serial: u64,
    failures: Arc<Mutex<Vec<String>>>,
    operations: Arc<AtomicU64>,
}

impl Worker {
    fn fail(&self, what: String) {
        self.failures.lock().unwrap_or_else(|p| p.into_inner()).push(what);
    }

    fn model_bytes(&self) -> usize {
        self.files.values().map(Vec::len).sum()
    }

    fn pick(&mut self) -> Option<String> {
        let count = self.files.len() as u64;
        (count > 0).then(|| self.files.keys().nth(self.rng.below(count) as usize).cloned()).flatten()
    }

    fn id(&self, name: &str) -> FsResult<ItemId> {
        Ok(self.fs.lookup(self.folder, name)?.id)
    }

    fn verify(&mut self, name: &str) -> FsResult<()> {
        let expected = self.files[name].clone();
        let id = self.id(name)?;
        let mut found = vec![0u8; expected.len() + 1];
        let got = self.fs.read(id, 0, &mut found)?;
        if got != expected.len() || found[..got] != expected[..] {
            let first = found[..got.min(expected.len())].iter().zip(&expected).position(|(a, b)| a != b);
            self.fail(format!("{name}: read {got} bytes, expected {}; first difference at {first:?}", expected.len()));
        }
        Ok(())
    }

    fn step(&mut self) -> FsResult<()> {
        let choice = self.rng.below(100);
        match self.pick() {
            Some(name) if choice < 25 => {
                let length = self.files[&name].len();
                let offset = self.rng.below(length as u64 + 1) as usize;
                let size = self.rng.size().min(4 << 20);
                let data = self.rng.bytes(size);
                self.fs.write(self.id(&name)?, offset as u64, &data)?;
                let content = self.files.get_mut(&name).expect("modelled file");
                if content.len() < offset + size {
                    content.resize(offset + size, 0);
                }
                content[offset..offset + size].copy_from_slice(&data);
            }
            Some(name) if choice < 50 => self.verify(&name)?,
            Some(name) if choice < 62 => {
                self.fs.remove(self.folder, &name)?;
                self.files.remove(&name);
            }
            Some(name) if choice < 70 => {
                self.serial += 1;
                let renamed = format!("renamed-{}", self.serial);
                self.fs.rename(self.folder, &name, self.folder, &renamed, false)?;
                let content = self.files.remove(&name).expect("modelled file");
                self.files.insert(renamed, content);
            }
            Some(name) if choice < 75 => {
                let size = self.rng.below(self.files[&name].len() as u64 + (64 << 10)) as usize;
                self.fs.truncate(self.id(&name)?, size as u64)?;
                self.files.get_mut(&name).expect("modelled file").resize(size, 0);
            }
            _ if self.model_bytes() < MODEL_BYTES_PER_WORKER => {
                self.serial += 1;
                let name = format!("file-{}", self.serial);
                let size = self.rng.size();
                let data = self.rng.bytes(size);
                let created = self.fs.create(self.folder, &name, Kind::File)?;
                self.fs.write(created.id, 0, &data)?;
                self.files.insert(name, data);
            }
            _ => {}
        }
        self.operations.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

type FsResult<T> = Result<T, FsError>;

pub fn run(fixture: PathBuf, seconds: u64) -> Outcome<bool> {
    let image = PathBuf::from("target/scratch/concurrent-flush.img");
    let _ = std::fs::remove_file(&image);
    if !Command::new("cp").arg("-c").arg(&fixture).arg(&image).status()?.success() {
        return Err("clone failed".into());
    }
    let baseline = check(&Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?)?;
    let (fs, report) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::WriteImage)?), Mode::ReadWrite)?;
    if !report.writable {
        return Err(format!("not writable: {:?}", report.reason).into());
    }
    fs.set_durability(Durability::Within(Duration::from_millis(5)));
    let fs = Arc::new(fs);
    let syncs = Arc::new(AtomicU64::new(0));
    fs.observe_syncs(Box::new({
        let syncs = syncs.clone();
        move |_, _, _| {
            syncs.fetch_add(1, Ordering::Relaxed);
        }
    }));
    let root = fs.root()?;
    let failures = Arc::new(Mutex::new(Vec::new()));
    let operations = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut workers = Vec::new();
    for index in 0..WORKERS {
        let folder = fs.create(root, &format!("stress-{index}"), Kind::Directory)?.id;
        let mut worker = Worker {
            fs: fs.clone(),
            folder,
            rng: Rng(0x9E37_79B9_7F4A_7C15 ^ ((index + 1) * 0x1000_0001)),
            files: BTreeMap::new(),
            serial: 0,
            failures: failures.clone(),
            operations: operations.clone(),
        };
        workers.push(std::thread::spawn(move || {
            while Instant::now() < deadline {
                if let Err(e) = worker.step() {
                    worker.fail(format!("operation failed: {e}"));
                    break;
                }
            }
            worker
        }));
    }
    let syncer = std::thread::spawn({
        let (fs, stop, failures) = (fs.clone(), stop.clone(), failures.clone());
        move || {
            let mut rng = Rng(42);
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(rng.below(30)));
                if let Err(e) = fs.sync() {
                    failures.lock().unwrap_or_else(|p| p.into_inner()).push(format!("explicit sync failed: {e}"));
                }
            }
        }
    });
    let mut finished = Vec::new();
    for worker in workers {
        finished.push(worker.join().map_err(|_| "worker panicked")?);
    }
    stop.store(true, Ordering::Relaxed);
    syncer.join().map_err(|_| "syncer panicked")?;
    let mut live = 0;
    for worker in &mut finished {
        let names: Vec<String> = worker.files.keys().cloned().collect();
        for name in names {
            worker.verify(&name)?;
            live += 1;
        }
    }
    let models: Vec<(ItemId, BTreeMap<String, Vec<u8>>)> = finished.into_iter().map(|w| (w.folder, w.files)).collect();
    let flushes = syncs.load(Ordering::Relaxed);
    let fs = Arc::try_unwrap(fs).map_err(|_| "filesystem still shared")?;
    fs.unmount()?;
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::ReadOnly)?), Mode::ReadOnly)?;
    let mut failures = failures.lock().unwrap_or_else(|p| p.into_inner()).clone();
    for (folder, files) in &models {
        for (name, expected) in files {
            let id = fs.lookup(*folder, name)?.id;
            let mut found = vec![0u8; expected.len() + 1];
            let got = fs.read(id, 0, &mut found)?;
            if got != expected.len() || found[..got] != expected[..] {
                failures.push(format!("after remount {name}: read {got} bytes, expected {}", expected.len()));
            }
        }
    }
    drop(fs);
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let report = check(&volume)?;
    let fresh = report.findings_absent_from(&baseline);
    for finding in fresh.iter().take(5) {
        failures.push(format!("check: {:?} [{}] {}", finding.severity, finding.check, finding.message));
    }
    if volume.is_dirty()? {
        failures.push("dirty flag left set".into());
    }
    println!("operations {}  flushes {flushes}  live files verified {live}  new check findings {}", operations.load(Ordering::Relaxed), fresh.len());
    for failure in failures.iter().take(10) {
        println!("FAIL {failure}");
    }
    println!("failures {}", failures.len());
    Ok(failures.is_empty())
}
