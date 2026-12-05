use std::time::{SystemTime, UNIX_EPOCH};

const UNIX_EPOCH_AS_NT: u64 = 116_444_736_000_000_000;

pub fn nt_now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    UNIX_EPOCH_AS_NT + since.as_secs() * 10_000_000 + since.subsec_nanos() as u64 / 100
}
