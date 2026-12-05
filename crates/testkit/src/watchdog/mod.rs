use std::thread;
use std::time::Duration;

const DEFAULT_LIMIT_MIB: u64 = 2048;
const POLL: Duration = Duration::from_millis(20);

#[repr(C)]
#[derive(Default)]
struct Usage {
    times: [i64; 4],
    max_resident_bytes: i64,
    rest: [i64; 13],
}

unsafe extern "C" {
    fn getrusage(who: i32, usage: *mut Usage) -> i32;
}

pub fn peak_resident_mib() -> u64 {
    let mut usage = Usage::default();
    unsafe { getrusage(0, &mut usage) };
    usage.max_resident_bytes as u64 >> 20
}

pub fn guard_memory() {
    let limit = std::env::var("MNTR_RSS_LIMIT_MIB").ok().and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_LIMIT_MIB);
    thread::spawn(move || {
        loop {
            let peak = peak_resident_mib();
            if peak > limit {
                eprintln!("watchdog: resident memory {peak} MiB exceeded {limit} MiB, aborting");
                std::process::abort();
            }
            thread::sleep(POLL);
        }
    });
}
