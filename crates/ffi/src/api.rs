use std::ffi::{CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use mntr_fs::{Filesystem, FsError, FsResult, ItemId, Kind, Mode, NewTimes, XattrPolicy};

use crate::device::{CallbackDevice, MntrDevice};
use crate::types::{DIRECTORY, MntrAttributes, MntrCheckSummary, MntrMountReport, MntrNewTimes, MntrSpace, copy_reason, kind_code, text};

pub struct MntrFs(Filesystem);

const EIO: i32 = 5;
const ERANGE: i32 = 34;
const EINVAL: i32 = 22;

fn guarded(body: impl FnOnce() -> FsResult<()>) -> i32 {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => e.errno(),
        Err(_) => EIO,
    }
}

fn filesystem<'a>(fs: *const MntrFs) -> FsResult<&'a Filesystem> {
    unsafe { fs.as_ref() }.map(|f| &f.0).ok_or_else(|| FsError::InvalidName("null filesystem".into()))
}

fn bytes<'a>(buffer: *const u8, length: u64) -> &'a [u8] {
    if buffer.is_null() || length == 0 { &[] } else { unsafe { std::slice::from_raw_parts(buffer, length as usize) } }
}

fn bytes_mut<'a>(buffer: *mut u8, length: u64) -> &'a mut [u8] {
    if buffer.is_null() || length == 0 { &mut [] } else { unsafe { std::slice::from_raw_parts_mut(buffer, length as usize) } }
}

fn store<T>(out: *mut T, value: T) {
    if let Some(slot) = unsafe { out.as_mut() } {
        *slot = value;
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_mount(device: MntrDevice, writable: bool, report: *mut MntrMountReport, error: *mut i32) -> *mut MntrFs {
    let mut mounted = std::ptr::null_mut();
    let code = guarded(|| {
        let mode = if writable { Mode::ReadWrite } else { Mode::ReadOnly };
        let (fs, outcome) = Filesystem::mount(Arc::new(CallbackDevice::new(device)), mode)?;
        if let Some(report) = unsafe { report.as_mut() } {
            report.writable = outcome.writable;
            report.repaired = outcome.repaired as u64;
            report.left_for_chkdsk = outcome.left_for_chkdsk as u64;
            copy_reason(&mut report.reason, outcome.reason.as_deref().unwrap_or(""));
        }
        mounted = Box::into_raw(Box::new(MntrFs(fs)));
        Ok(())
    });
    store(error, code);
    mounted
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_unmount(fs: *mut MntrFs) -> i32 {
    if fs.is_null() {
        return EINVAL;
    }
    let owned = unsafe { Box::from_raw(fs) };
    guarded(move || owned.0.unmount())
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_sync(fs: *const MntrFs) -> i32 {
    guarded(|| filesystem(fs)?.sync())
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_root(fs: *const MntrFs, id: *mut u64) -> i32 {
    guarded(|| {
        store(id, filesystem(fs)?.root()?.0);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_attributes(fs: *const MntrFs, id: u64, out: *mut MntrAttributes) -> i32 {
    guarded(|| {
        store(out, MntrAttributes::from(&filesystem(fs)?.attributes(ItemId(id))?));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_lookup(fs: *const MntrFs, directory: u64, name: *const c_char, out: *mut MntrAttributes) -> i32 {
    guarded(|| {
        store(out, MntrAttributes::from(&filesystem(fs)?.lookup(ItemId(directory), text(name)?)?));
        Ok(())
    })
}

const PAGE: usize = 256;

#[unsafe(no_mangle)]
pub extern "C" fn mntr_read_directory(
    fs: *const MntrFs,
    directory: u64,
    cookie: u64,
    sink: extern "C" fn(*mut c_void, *const c_char, u64, u32, u64) -> bool,
    context: *mut c_void,
    verifier: *mut u64,
) -> i32 {
    guarded(|| {
        let fs = filesystem(fs)?;
        let mut next = cookie;
        loop {
            let (entries, stamp) = fs.read_directory(ItemId(directory), next, PAGE)?;
            store(verifier, stamp);
            let Some(last) = entries.last() else { return Ok(()) };
            next = last.cookie;
            for entry in &entries {
                let name = CString::new(entry.name.as_str()).map_err(|_| FsError::Io("name contains NUL".into()))?;
                if !sink(context, name.as_ptr(), entry.id.0, kind_code(entry.kind), entry.cookie) {
                    return Ok(());
                }
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_read(fs: *const MntrFs, id: u64, offset: u64, buffer: *mut u8, length: u64, done: *mut u64) -> i32 {
    guarded(|| {
        store(done, filesystem(fs)?.read(ItemId(id), offset, bytes_mut(buffer, length))? as u64);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_write(fs: *const MntrFs, id: u64, offset: u64, buffer: *const u8, length: u64) -> i32 {
    guarded(|| filesystem(fs)?.write(ItemId(id), offset, bytes(buffer, length)))
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_truncate(fs: *const MntrFs, id: u64, size: u64) -> i32 {
    guarded(|| filesystem(fs)?.truncate(ItemId(id), size))
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_set_times(fs: *const MntrFs, id: u64, times: *const MntrNewTimes, out: *mut MntrAttributes) -> i32 {
    guarded(|| {
        let times = unsafe { times.as_ref() }.ok_or_else(|| FsError::InvalidName("null times".into()))?;
        let pick = |set: bool, time: crate::types::MntrTime| set.then(|| time.timestamp());
        let wanted = NewTimes {
            created: pick(times.set_created, times.created),
            modified: pick(times.set_modified, times.modified),
            changed: pick(times.set_changed, times.changed),
            accessed: pick(times.set_accessed, times.accessed),
        };
        store(out, MntrAttributes::from(&filesystem(fs)?.set_times(ItemId(id), wanted)?));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_create(fs: *const MntrFs, directory: u64, name: *const c_char, kind: u32, out: *mut MntrAttributes) -> i32 {
    guarded(|| {
        let kind = if kind == DIRECTORY { Kind::Directory } else { Kind::File };
        store(out, MntrAttributes::from(&filesystem(fs)?.create(ItemId(directory), text(name)?, kind)?));
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_remove(fs: *const MntrFs, directory: u64, name: *const c_char) -> i32 {
    guarded(|| filesystem(fs)?.remove(ItemId(directory), text(name)?))
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_rename(fs: *const MntrFs, from_directory: u64, from: *const c_char, to_directory: u64, to: *const c_char, replace: bool) -> i32 {
    guarded(|| filesystem(fs)?.rename(ItemId(from_directory), text(from)?, ItemId(to_directory), text(to)?, replace))
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_xattr_names(fs: *const MntrFs, id: u64, sink: extern "C" fn(*mut c_void, *const c_char), context: *mut c_void) -> i32 {
    guarded(|| {
        for name in filesystem(fs)?.xattr_names(ItemId(id))? {
            let name = CString::new(name).map_err(|_| FsError::Io("xattr name contains NUL".into()))?;
            sink(context, name.as_ptr());
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_xattr_get(fs: *const MntrFs, id: u64, name: *const c_char, buffer: *mut u8, capacity: u64, length: *mut u64) -> i32 {
    let mut too_small = false;
    let code = guarded(|| {
        let value = filesystem(fs)?.xattr(ItemId(id), text(name)?)?;
        store(length, value.len() as u64);
        if buffer.is_null() {
            return Ok(());
        }
        if (value.len() as u64) > capacity {
            too_small = true;
            return Ok(());
        }
        unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), buffer, value.len()) };
        Ok(())
    });
    if code == 0 && too_small { ERANGE } else { code }
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_xattr_set(fs: *const MntrFs, id: u64, name: *const c_char, value: *const u8, length: u64, policy: u32) -> i32 {
    guarded(|| {
        let policy = match policy {
            1 => XattrPolicy::CreateOnly,
            2 => XattrPolicy::ReplaceOnly,
            _ => XattrPolicy::Either,
        };
        filesystem(fs)?.set_xattr(ItemId(id), text(name)?, bytes(value, length), policy)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_xattr_remove(fs: *const MntrFs, id: u64, name: *const c_char) -> i32 {
    guarded(|| filesystem(fs)?.remove_xattr(ItemId(id), text(name)?))
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_check(fs: *const MntrFs, out: *mut MntrCheckSummary) -> i32 {
    guarded(|| {
        let summary = filesystem(fs)?.check()?;
        store(out, MntrCheckSummary { errors: summary.errors, leaks: summary.leaks, notes: summary.notes });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn mntr_space(fs: *const MntrFs, out: *mut MntrSpace) -> i32 {
    guarded(|| {
        let space = filesystem(fs)?.space()?;
        store(out, MntrSpace { cluster_size: space.cluster_size, total_clusters: space.total_clusters, free_clusters: space.free_clusters });
        Ok(())
    })
}
