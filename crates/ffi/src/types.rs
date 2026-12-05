use std::ffi::{CStr, c_char};

use mntr_fs::{Attributes, FsError, Kind, Timestamp};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MntrTime {
    pub seconds: i64,
    pub nanoseconds: i64,
}

impl MntrTime {
    pub fn from(timestamp: Timestamp) -> Self {
        let nanos = timestamp.unix_nanos();
        Self { seconds: nanos.div_euclid(1_000_000_000) as i64, nanoseconds: nanos.rem_euclid(1_000_000_000) as i64 }
    }

    pub fn timestamp(self) -> Timestamp {
        Timestamp::from_unix_nanos(self.seconds as i128 * 1_000_000_000 + self.nanoseconds as i128)
    }
}

pub const FILE: u32 = 0;
pub const DIRECTORY: u32 = 1;

pub fn kind_code(kind: Kind) -> u32 {
    match kind {
        Kind::File => FILE,
        Kind::Directory => DIRECTORY,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MntrAttributes {
    pub id: u64,
    pub parent: u64,
    pub kind: u32,
    pub flags: u32,
    pub size: u64,
    pub allocated: u64,
    pub links: u32,
    pub created: MntrTime,
    pub modified: MntrTime,
    pub changed: MntrTime,
    pub accessed: MntrTime,
}

impl From<&Attributes> for MntrAttributes {
    fn from(a: &Attributes) -> Self {
        Self {
            id: a.id.0,
            parent: a.parent.0,
            kind: kind_code(a.kind),
            flags: a.flags,
            size: a.size,
            allocated: a.allocated,
            links: a.links as u32,
            created: MntrTime::from(a.created),
            modified: MntrTime::from(a.modified),
            changed: MntrTime::from(a.changed),
            accessed: MntrTime::from(a.accessed),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MntrNewTimes {
    pub set_created: bool,
    pub set_modified: bool,
    pub set_changed: bool,
    pub set_accessed: bool,
    pub created: MntrTime,
    pub modified: MntrTime,
    pub changed: MntrTime,
    pub accessed: MntrTime,
}

#[repr(C)]
pub struct MntrMountReport {
    pub writable: bool,
    pub repaired: u64,
    pub left_for_chkdsk: u64,
    pub reason: [c_char; 512],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MntrCheckSummary {
    pub errors: u64,
    pub leaks: u64,
    pub notes: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MntrSpace {
    pub cluster_size: u32,
    pub total_clusters: u64,
    pub free_clusters: u64,
}

pub fn text<'a>(name: *const c_char) -> Result<&'a str, FsError> {
    if name.is_null() {
        return Err(FsError::InvalidName("null name".into()));
    }
    unsafe { CStr::from_ptr(name) }.to_str().map_err(|_| FsError::InvalidName("name is not UTF-8".into()))
}

pub fn copy_reason(target: &mut [c_char; 512], reason: &str) {
    let bytes = reason.as_bytes();
    let length = bytes.len().min(target.len() - 1);
    for (slot, &byte) in target.iter_mut().zip(&bytes[..length]) {
        *slot = byte as c_char;
    }
    target[length] = 0;
}
