use std::ffi::{CStr, c_char, c_void};

use crate::corefoundation::{self as cf, CFArrayRef, CFDictionaryRef, CFRunLoopRef, CFStringRef, Owned};

type DASessionRef = *const c_void;
type DADiskRef = *const c_void;
type DADissenterRef = *const c_void;

const NOT_PERMITTED: i32 = 0xF8DA_0008_u32 as i32;

#[link(name = "DiskArbitration", kind = "framework")]
unsafe extern "C" {
    static kDADiskDescriptionVolumeKindKey: CFStringRef;
    static kDADiskDescriptionVolumeNameKey: CFStringRef;
    static kDADiskDescriptionVolumePathKey: CFStringRef;
    static kDADiskDescriptionDeviceModelKey: CFStringRef;
    static kDADiskDescriptionWatchVolumePath: CFArrayRef;
    fn DASessionCreate(allocator: *const c_void) -> DASessionRef;
    fn DASessionScheduleWithRunLoop(session: DASessionRef, run_loop: CFRunLoopRef, mode: CFStringRef);
    fn DARegisterDiskMountApprovalCallback(session: DASessionRef, matching: CFDictionaryRef, callback: extern "C" fn(DADiskRef, *mut c_void) -> DADissenterRef, context: *mut c_void);
    fn DARegisterDiskDisappearedCallback(session: DASessionRef, matching: CFDictionaryRef, callback: extern "C" fn(DADiskRef, *mut c_void), context: *mut c_void);
    fn DARegisterDiskDescriptionChangedCallback(session: DASessionRef, matching: CFDictionaryRef, watch: CFArrayRef, callback: extern "C" fn(DADiskRef, CFArrayRef, *mut c_void), context: *mut c_void);
    fn DADiskCopyDescription(disk: DADiskRef) -> CFDictionaryRef;
    fn DADiskGetBSDName(disk: DADiskRef) -> *const c_char;
    fn DADissenterCreate(allocator: *const c_void, status: i32, reason: CFStringRef) -> DADissenterRef;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sighting {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub model: String,
    pub mounted: bool,
}

impl Sighting {
    pub fn is_disk_image(&self) -> bool {
        self.model == "Disk Image"
    }
}

pub enum Verdict {
    Allow,
    Refuse(String),
}

pub trait Watcher: Sync {
    fn mount_requested(&self, disk: &Sighting) -> Verdict;
    fn unmounted(&self, disk: &Sighting);
    fn disappeared(&self, disk: &Sighting);
}

pub fn watch(watcher: &'static dyn Watcher) {
    let context = Box::into_raw(Box::new(watcher)) as *mut c_void;
    unsafe {
        let session = DASessionCreate(std::ptr::null());
        DARegisterDiskMountApprovalCallback(session, std::ptr::null(), approve, context);
        DARegisterDiskDisappearedCallback(session, std::ptr::null(), vanished, context);
        DARegisterDiskDescriptionChangedCallback(session, std::ptr::null(), kDADiskDescriptionWatchVolumePath, changed, context);
        DASessionScheduleWithRunLoop(session, cf::CFRunLoopGetCurrent(), cf::kCFRunLoopDefaultMode);
    }
}

fn sighting(disk: DADiskRef) -> Option<Sighting> {
    let name = unsafe { DADiskGetBSDName(disk) };
    if name.is_null() {
        return None;
    }
    let description = Owned::new(unsafe { DADiskCopyDescription(disk) })?;
    let raw = description.get();
    unsafe {
        Some(Sighting {
            id: CStr::from_ptr(name).to_string_lossy().into_owned(),
            kind: cf::text_value(raw, kDADiskDescriptionVolumeKindKey).unwrap_or_default(),
            label: cf::text_value(raw, kDADiskDescriptionVolumeNameKey).unwrap_or_default(),
            model: cf::text_value(raw, kDADiskDescriptionDeviceModelKey).unwrap_or_default(),
            mounted: cf::has_value(raw, kDADiskDescriptionVolumePathKey),
        })
    }
}

fn watcher<'a>(context: *mut c_void) -> &'a dyn Watcher {
    unsafe { *(context as *const &'static dyn Watcher) }
}

extern "C" fn approve(disk: DADiskRef, context: *mut c_void) -> DADissenterRef {
    let Some(seen) = sighting(disk) else {
        return std::ptr::null();
    };
    match watcher(context).mount_requested(&seen) {
        Verdict::Allow => std::ptr::null(),
        Verdict::Refuse(reason) => unsafe { DADissenterCreate(std::ptr::null(), NOT_PERMITTED, cf::string(&reason).get()) },
    }
}

extern "C" fn vanished(disk: DADiskRef, context: *mut c_void) {
    if let Some(seen) = sighting(disk) {
        watcher(context).disappeared(&seen);
    }
}

extern "C" fn changed(disk: DADiskRef, _keys: CFArrayRef, context: *mut c_void) {
    if let Some(seen) = sighting(disk).filter(|s| !s.mounted) {
        watcher(context).unmounted(&seen);
    }
}
