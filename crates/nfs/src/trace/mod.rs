use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

const DRAIN_EVERY: Duration = Duration::from_millis(100);

static PENDING: Mutex<Vec<u8>> = Mutex::new(Vec::new());

macro_rules! emit {
    ($($argument:tt)*) => {{
        let mut pending = PENDING.lock().unwrap_or_else(|p| p.into_inner());
        let _ = writeln!(pending, $($argument)*);
    }};
}

fn drain() {
    loop {
        std::thread::sleep(DRAIN_EVERY);
        let lines = std::mem::take(&mut *PENDING.lock().unwrap_or_else(|p| p.into_inner()));
        let _ = std::io::stderr().write_all(&lines);
    }
}

fn millis() -> u128 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros()
}

fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        let on = std::env::var("MNTR_NFS_TRACE").is_ok_and(|v| v == "1");
        if on {
            std::thread::spawn(drain);
        }
        on
    })
}

pub fn call(xid: u32, program: u32, procedure: u32, uid: u32) {
    if enabled() {
        emit!("{} call xid {xid:08x} program {program} procedure {procedure} uid {uid}", millis());
    }
}

pub fn name(procedure: &str, name: &str) {
    if enabled() {
        let bytes: Vec<String> = name.bytes().map(|b| format!("{b:02x}")).collect();
        emit!("name {procedure} {}", bytes.join(""));
    }
}

pub fn duplicate(xid: u32, answered: bool) {
    if enabled() {
        emit!("duplicate xid {xid:08x} {}", if answered { "answered from cache" } else { "dropped while running" });
    }
}

pub fn finished(xid: u32, procedure: u32, micros: u128, reply: &[u8]) {
    if enabled() {
        let status = reply.get(24..28).map_or("-".into(), |word| u32::from_be_bytes(word.try_into().unwrap_or_default()).to_string());
        emit!("{} done xid {xid:08x} procedure {procedure} micros {micros} status {status}", millis());
    }
}

pub fn write(file: u64, offset: u64, length: usize, size_before: u64, stable: u32) {
    if enabled() {
        emit!("write file {file:x} offset {offset} length {length} size_before {size_before} stable {stable}");
    }
}

pub fn commit(file: u64, offset: u64, count: u32) {
    if enabled() {
        emit!("commit file {file:x} offset {offset} count {count}");
    }
}

pub fn read(file: u64, offset: u64, count: u32) {
    if enabled() {
        emit!("read file {file:x} offset {offset} count {count}");
    }
}

pub fn flushed(levels: usize, micros: u128, reason: &str) {
    if enabled() {
        emit!("{} flushed levels {levels} micros {micros} reason {reason}", millis());
    }
}

pub fn observe_flushes(fs: &mntr_fs::Filesystem) {
    if enabled() {
        fs.observe_syncs(Box::new(|levels, spent, reason| flushed(levels, spent.as_micros(), &format!("{reason:?}"))));
        fs.observe_prefetch(Box::new(|id, offset, count| emit!("prefetch file {:x} offset {offset} count {count}", id.0)));
    }
}
