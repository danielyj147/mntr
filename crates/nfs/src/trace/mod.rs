use std::sync::OnceLock;

fn millis() -> u128 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros()
}

fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("MNTR_NFS_TRACE").is_ok_and(|v| v == "1"))
}

pub fn call(xid: u32, program: u32, procedure: u32, uid: u32) {
    if enabled() {
        eprintln!("{} call xid {xid:08x} program {program} procedure {procedure} uid {uid}", millis());
    }
}

pub fn name(procedure: &str, name: &str) {
    if enabled() {
        let bytes: Vec<String> = name.bytes().map(|b| format!("{b:02x}")).collect();
        eprintln!("name {procedure} {}", bytes.join(""));
    }
}

pub fn duplicate(xid: u32, answered: bool) {
    if enabled() {
        eprintln!("duplicate xid {xid:08x} {}", if answered { "answered from cache" } else { "dropped while running" });
    }
}

pub fn finished(xid: u32, procedure: u32, micros: u128) {
    if enabled() {
        eprintln!("{} done xid {xid:08x} procedure {procedure} micros {micros}", millis());
    }
}

pub fn write(file: u64, offset: u64, length: usize, size_before: u64) {
    if enabled() {
        eprintln!("write file {file:x} offset {offset} length {length} size_before {size_before}");
    }
}

pub fn read(file: u64, offset: u64, count: u32) {
    if enabled() {
        eprintln!("read file {file:x} offset {offset} count {count}");
    }
}
