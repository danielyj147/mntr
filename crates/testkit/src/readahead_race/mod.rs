use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use mntr_fs::{Filesystem, ItemId, Kind, Mode};
use ntfs::disk::{Access, FileDevice};

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

const FILE_BYTES: usize = 12 << 20;
const REQUEST: usize = 256 << 10;
const MUTATE_AT: usize = 6 << 20;
const ROUNDS: u64 = 40;

fn pattern(round: u64, len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i as u64).wrapping_mul(2654435761) >> 7).wrapping_add(round * 31) as u8).collect()
}

fn read_through(fs: &Filesystem, id: ItemId, from: usize, model: &[u8], failures: &mut Vec<String>, round: u64) -> Outcome<()> {
    let mut offset = from;
    let mut buf = vec![0u8; REQUEST];
    loop {
        let got = fs.read(id, offset as u64, &mut buf)?;
        let expected = model.len().saturating_sub(offset).min(REQUEST);
        if got != expected || buf[..got] != model[offset..offset + got] {
            failures.push(format!("round {round}: read at {offset} returned {got} bytes, expected {expected}, content {}", if got == expected { "differs" } else { "-" }));
            return Ok(());
        }
        if got == 0 {
            return Ok(());
        }
        offset += got;
    }
}

pub fn run(fixture: PathBuf) -> Outcome<bool> {
    let image = PathBuf::from("target/scratch/readahead-race.img");
    if !Command::new("cp").arg("-c").arg(&fixture).arg(&image).status()?.success() {
        return Err("could not copy the fixture".into());
    }
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::WriteImage)?), Mode::ReadWrite)?;
    let root = fs.root()?;
    let mut failures = Vec::new();
    for round in 0..ROUNDS {
        let id = fs.create(root, &format!("race-{round}.bin"), Kind::File)?.id;
        let mut model = pattern(round, FILE_BYTES);
        fs.write(id, 0, &model)?;
        let mut offset = 0;
        let mut buf = vec![0u8; REQUEST];
        while offset < MUTATE_AT {
            offset += fs.read(id, offset as u64, &mut buf)?;
        }
        std::thread::sleep(Duration::from_millis(20));
        if round % 2 == 0 {
            let fresh = pattern(round + 1000, 1 << 20);
            let at = MUTATE_AT + (512 << 10);
            fs.write(id, at as u64, &fresh)?;
            model[at..at + fresh.len()].copy_from_slice(&fresh);
        } else {
            let keep = MUTATE_AT + (384 << 10);
            fs.truncate(id, keep as u64)?;
            model.truncate(keep);
        }
        read_through(&fs, id, MUTATE_AT, &model, &mut failures, round)?;
    }
    let hits = fs.prefetch_hits();
    fs.unmount()?;
    println!("rounds {ROUNDS}  prefetch hits {hits}  stale reads {}", failures.len());
    for failure in failures.iter().take(5) {
        println!("  {failure}");
    }
    let passed = failures.is_empty() && hits > 0;
    println!("verdict: {}", if passed { "PASS" } else { "FAIL" });
    Ok(passed)
}
