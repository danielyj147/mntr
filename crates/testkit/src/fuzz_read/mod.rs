use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use mntr_fs::{Filesystem, ItemId, Kind, Mode, XattrPolicy};
use ntfs::disk::{Access, BlockDevice, FileDevice};

const PAGE: u64 = 4096;
const ROUND_LIMIT: Duration = Duration::from_secs(30);
const LISTING_PAGE: usize = 256;

static PANICS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Overlay {
    base: Arc<Vec<u8>>,
    pages: Mutex<HashMap<u64, Vec<u8>>>,
    touched: Option<Mutex<BTreeSet<u64>>>,
}

impl Overlay {
    fn new(base: Arc<Vec<u8>>, recording: bool) -> Self {
        Overlay { base, pages: Mutex::new(HashMap::new()), touched: recording.then(|| Mutex::new(BTreeSet::new())) }
    }

    fn poke(&self, at: u64, bytes: &[u8]) {
        let _ = self.write_blocks(at, bytes);
    }

    fn peek(&self, at: u64, length: usize) -> Vec<u8> {
        let mut bytes = vec![0; length];
        let _ = self.read_blocks(at, &mut bytes);
        bytes
    }
}

impl BlockDevice for Overlay {
    fn block_size(&self) -> u64 {
        512
    }

    fn size(&self) -> u64 {
        self.base.len() as u64
    }

    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if offset + buf.len() as u64 > self.size() {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "read beyond the device"));
        }
        let pages = self.pages.lock().unwrap_or_else(|p| p.into_inner());
        let mut done = 0;
        while done < buf.len() {
            let at = offset + done as u64;
            let (index, within) = (at / PAGE, (at % PAGE) as usize);
            let take = (PAGE as usize - within).min(buf.len() - done);
            if let Some(touched) = &self.touched {
                touched.lock().unwrap_or_else(|p| p.into_inner()).insert(index);
            }
            match pages.get(&index) {
                Some(page) => buf[done..done + take].copy_from_slice(&page[within..within + take]),
                None => buf[done..done + take].copy_from_slice(&self.base[at as usize..at as usize + take]),
            }
            done += take;
        }
        Ok(())
    }

    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        if offset + buf.len() as u64 > self.size() {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "write beyond the device"));
        }
        let mut pages = self.pages.lock().unwrap_or_else(|p| p.into_inner());
        let mut done = 0;
        while done < buf.len() {
            let at = offset + done as u64;
            let (index, within) = (at / PAGE, (at % PAGE) as usize);
            let take = (PAGE as usize - within).min(buf.len() - done);
            let start = (index * PAGE) as usize;
            let page = pages.entry(index).or_insert_with(|| self.base[start..start + PAGE as usize].to_vec());
            page[within..within + take].copy_from_slice(&buf[done..done + take]);
            done += take;
        }
        Ok(())
    }

    fn flush(&self) -> io::Result<()> {
        Ok(())
    }
}

struct Rng(u64);

impl Rng {
    fn for_round(seed: u64, round: u64) -> Self {
        let mut rng = Rng((seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ round.wrapping_mul(0xD1B5_4A32_D192_ED03)) | 1);
        rng.next();
        rng
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn populate(fixture: &PathBuf, image: &PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::copy(fixture, image)?;
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(image, Access::WriteImage)?), Mode::ReadWrite)?;
    let root = fs.root()?;
    let mut fragmented = Vec::new();
    for i in 0..300u32 {
        let name = match i % 4 {
            0 => format!("file {i:03}.txt"),
            1 => format!("파일 {i:03} é.dat"),
            2 => format!("{}-{i}", "long".repeat(30)),
            _ => format!("UPPER{i}.BIN"),
        };
        let made = fs.create(root, &name, Kind::File)?;
        let size = [0usize, 90, 700, 5000, 70_000][i as usize % 5];
        fs.write(made.id, 0, &vec![(i % 251) as u8; size])?;
        if i % 7 == 0 {
            fs.set_xattr(made.id, "com.example.small", b"blue", XattrPolicy::Either)?;
            fs.set_xattr(made.id, "com.example.large", &vec![b'x'; 5000], XattrPolicy::Either)?;
            fs.set_xattr(made.id, "com.apple.FinderInfo", &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0x0C, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], XattrPolicy::Either)?;
        }
        if i % 50 == 0 {
            fragmented.push(made.id);
        }
    }
    for step in 0..400u64 {
        for (n, id) in fragmented.iter().enumerate() {
            fs.write(*id, 70_000 + step * 4096, &[(n as u8).wrapping_add(step as u8); 4096])?;
        }
    }
    let big = fs.create(root, "big folder", Kind::Directory)?;
    for i in 0..3000u32 {
        fs.create(big.id, &format!("entry {i:05}"), Kind::File)?;
    }
    let mut deep = root;
    for level in 0..12 {
        deep = fs.create(deep, &format!("level {level}"), Kind::Directory)?.id;
        let leaf = fs.create(deep, "leaf.txt", Kind::File)?;
        fs.write(leaf.id, 0, format!("level {level}").as_bytes())?;
    }
    fs.sync()?;
    fs.unmount()?;
    Ok(())
}

fn read_some(fs: &Filesystem, id: ItemId) {
    let Ok(attributes) = fs.attributes(id) else { return };
    let mut buf = vec![0u8; 65536];
    let _ = fs.read(id, 0, &mut buf);
    let _ = fs.read(id, attributes.size.saturating_sub(4096), &mut buf[..4096]);
}

fn walk(fs: &Filesystem, content: bool) -> usize {
    let Ok(root) = fs.root() else { return 0 };
    let mut queue = VecDeque::from([root]);
    let mut seen = HashSet::new();
    let mut visited = 0;
    while let Some(directory) = queue.pop_front() {
        if !seen.insert(directory) || visited > 20_000 {
            continue;
        }
        let mut after: Option<String> = None;
        for _ in 0..100 {
            let Ok((page, _)) = fs.read_directory_after(directory, after.as_deref(), LISTING_PAGE) else { break };
            for entry in &page {
                visited += 1;
                let _ = fs.attributes(entry.id);
                let _ = fs.lookup(directory, &entry.name);
                if let Ok(names) = fs.xattr_names(entry.id) {
                    for name in names {
                        let _ = fs.xattr(entry.id, &name);
                    }
                }
                match entry.kind {
                    Kind::Directory => queue.push_back(entry.id),
                    Kind::File if content => read_some(fs, entry.id),
                    Kind::File => {}
                }
            }
            if page.len() < LISTING_PAGE {
                break;
            }
            after = page.last().map(|e| e.name.clone());
        }
    }
    visited
}

fn change(fs: &Filesystem) {
    let Ok(root) = fs.root() else { return };
    if let Ok(made) = fs.create(root, "fuzz new.txt", Kind::File) {
        let _ = fs.write(made.id, 0, &[7u8; 9000]);
        let _ = fs.set_xattr(made.id, "com.example.fuzz", b"value", XattrPolicy::Either);
    }
    let _ = fs.create(root, "fuzz folder", Kind::Directory);
    if let Ok((page, _)) = fs.read_directory_after(root, None, 16) {
        if let Some(file) = page.iter().find(|e| e.kind == Kind::File) {
            let _ = fs.remove(root, &file.name);
        }
        if let Some(other) = page.iter().rev().find(|e| e.kind == Kind::File) {
            let _ = fs.rename(root, &other.name, root, "fuzz renamed", true);
        }
    }
    let _ = fs.sync();
}

fn mutate(device: &Overlay, targets: &[u64], rng: &mut Rng) -> Vec<String> {
    let most = std::env::var("MNTR_FUZZ_MUTATIONS").ok().and_then(|v| v.parse().ok()).unwrap_or(4u64);
    let mut done = Vec::new();
    for _ in 0..1 + rng.below(most) {
        let page = targets[rng.below(targets.len() as u64) as usize];
        let at = page * PAGE + rng.below(PAGE);
        let description = match rng.below(5) {
            0 => {
                let bit = 1u8 << rng.below(8);
                let byte = device.peek(at, 1)[0] ^ bit;
                device.poke(at, &[byte]);
                format!("bit {bit:#04x} at {at:#x}")
            }
            1 => {
                let byte = rng.below(256) as u8;
                device.poke(at, &[byte]);
                format!("byte {byte:#04x} at {at:#x}")
            }
            2 => {
                let at = at & !1;
                let value = [0u16, 0xFFFF, 1, 0x8000, rng.below(0x10000) as u16, rng.below(1024) as u16][rng.below(6) as usize];
                device.poke(at, &value.to_le_bytes());
                format!("u16 {value:#x} at {at:#x}")
            }
            3 => {
                let at = at & !3;
                let value = [0u32, u32::MAX, 0x7FFF_FFFF, rng.below(1 << 32) as u32, rng.below(4096) as u32][rng.below(5) as usize];
                device.poke(at, &value.to_le_bytes());
                format!("u32 {value:#x} at {at:#x}")
            }
            _ => {
                let at = at & !7;
                let value = [0u64, u64::MAX, rng.next(), rng.below(1 << 20)][rng.below(4) as usize];
                device.poke(at, &value.to_le_bytes());
                format!("u64 {value:#x} at {at:#x}")
            }
        };
        done.push(description);
    }
    done
}

fn round(device: Arc<Overlay>, writable: bool) -> Option<(usize, bool)> {
    let mode = if writable { Mode::ReadWrite } else { Mode::ReadOnly };
    let (fs, _) = Filesystem::mount(device, mode).ok()?;
    let visited = walk(&fs, true);
    let changed = writable && fs.is_writable();
    if changed {
        change(&fs);
        walk(&fs, false);
    }
    let _ = fs.unmount();
    Some((visited, changed))
}

pub fn run(fixture: PathBuf, seed: u64, rounds: u64, only: Option<u64>) -> Result<bool, Box<dyn std::error::Error>> {
    let image = std::env::temp_dir().join(format!("mntr-fuzz-{}.img", std::process::id()));
    populate(&fixture, &image)?;
    let base = Arc::new(std::fs::read(&image)?);
    std::fs::remove_file(&image)?;
    let recorder = Arc::new(Overlay::new(base.clone(), true));
    let (fs, _) = Filesystem::mount(recorder.clone(), Mode::ReadOnly)?;
    let clean_items = walk(&fs, false);
    fs.unmount()?;
    let targets: Vec<u64> = recorder.touched.as_ref().map(|t| t.lock().unwrap_or_else(|p| p.into_inner()).iter().copied().collect()).unwrap_or_default();
    println!("base image: {clean_items} items, {} metadata pages to corrupt", targets.len());
    panic::set_hook(Box::new(|info| {
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let message = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let trace = std::backtrace::Backtrace::force_capture().to_string();
        let ours: Vec<&str> = trace.lines().filter(|l| l.contains("at ./crates/") || l.contains("crates/ntfs") || l.contains("crates/fs")).take(6).map(str::trim).collect();
        let place = ours.first().map(|l| l.trim_start_matches("at ").to_string()).unwrap_or(place);
        PANICS.lock().unwrap_or_else(|p| p.into_inner()).push(format!("{place}\t{message} | {}", ours.join(" <- ")));
    }));
    let mut found: BTreeMap<String, (u64, String, Vec<String>)> = BTreeMap::new();
    let mut first_round: BTreeMap<String, u64> = BTreeMap::new();
    let (mut mounted, mut refused, mut walked, mut written) = (0u64, 0u64, 0usize, 0u64);
    let range = match only {
        Some(one) => one..one + 1,
        None => 0..rounds,
    };
    for number in range {
        let mut rng = Rng::for_round(seed, number);
        let device = Arc::new(Overlay::new(base.clone(), false));
        let mutations = mutate(&device, &targets, &mut rng);
        let writable = number % 2 == 1;
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let outcome = panic::catch_unwind(AssertUnwindSafe(|| round(device, writable))).ok().flatten();
            let _ = send.send(outcome);
        });
        match receive.recv_timeout(ROUND_LIMIT) {
            Err(_) => {
                println!("HANG  round {number} ({}): {}", if writable { "read-write" } else { "read-only" }, mutations.join(", "));
                let stacks = std::env::temp_dir().join(format!("mntr-fuzz-hang-{seed}-{number}.txt"));
                let _ = std::process::Command::new("/usr/bin/sample").arg(std::process::id().to_string()).arg("3").arg("-file").arg(&stacks).output();
                println!("      stacks: {}", stacks.display());
                return Ok(false);
            }
            Ok(None) => refused += 1,
            Ok(Some((visited, changed))) => {
                mounted += 1;
                walked += visited;
                written += changed as u64;
            }
        }
        for panic in PANICS.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            let (place, message) = panic.split_once('\t').map(|(p, m)| (p.to_string(), m.to_string())).unwrap_or((panic.clone(), String::new()));
            first_round.entry(place.clone()).or_insert(number);
            found.entry(place).or_insert_with(|| (0, message, mutations.clone())).0 += 1;
        }
        if only.is_none() && number % 500 == 499 {
            println!("{} rounds, {} distinct panic sites", number + 1, found.len());
        }
        if only.is_some() {
            println!("round {number} ({}): {}", if writable { "read-write" } else { "read-only" }, mutations.join(", "));
        }
    }
    for (place, (count, message, mutations)) in &found {
        println!("PANIC {place} x{count}: {message}\n      first in round {}: {}", first_round[place], mutations.join(", "));
    }
    println!("{mounted} rounds mounted ({written} of them wrote), {refused} refused or panicked, {} items visited per mounted round", walked / mounted.max(1) as usize);
    println!("{} distinct panic sites", found.len());
    Ok(found.is_empty())
}
