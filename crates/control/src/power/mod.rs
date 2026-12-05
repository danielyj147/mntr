use std::ffi::c_void;

use crate::corefoundation::{self as cf, CFRunLoopSourceRef};

type IONotificationPortRef = *const c_void;
type IoConnect = u32;
type IoObject = u32;

const CAN_SYSTEM_SLEEP: u32 = 0xE000_0270;
const SYSTEM_WILL_SLEEP: u32 = 0xE000_0280;
const SYSTEM_HAS_POWERED_ON: u32 = 0xE000_0300;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IORegisterForSystemPower(context: *mut c_void, port: *mut IONotificationPortRef, callback: extern "C" fn(*mut c_void, IoObject, u32, *mut c_void), notifier: *mut IoObject) -> IoConnect;
    fn IONotificationPortGetRunLoopSource(port: IONotificationPortRef) -> CFRunLoopSourceRef;
    fn IOAllowPowerChange(connection: IoConnect, notification: isize) -> i32;
}

pub trait Sleeper: Sync {
    fn will_sleep(&self);
    fn woke(&self);
}

struct Registration {
    sleeper: &'static dyn Sleeper,
    connection: IoConnect,
}

pub fn watch(sleeper: &'static dyn Sleeper) -> Result<(), String> {
    let registration = Box::into_raw(Box::new(Registration { sleeper, connection: 0 }));
    let mut port: IONotificationPortRef = std::ptr::null();
    let mut notifier: IoObject = 0;
    let connection = unsafe { IORegisterForSystemPower(registration as *mut c_void, &mut port, notified, &mut notifier) };
    if connection == 0 {
        return Err("IORegisterForSystemPower failed".into());
    }
    unsafe {
        (*registration).connection = connection;
        cf::CFRunLoopAddSource(cf::CFRunLoopGetCurrent(), IONotificationPortGetRunLoopSource(port), cf::kCFRunLoopDefaultMode);
    }
    Ok(())
}

extern "C" fn notified(context: *mut c_void, _service: IoObject, message: u32, argument: *mut c_void) {
    let registration = unsafe { &*(context as *const Registration) };
    match message {
        CAN_SYSTEM_SLEEP => unsafe {
            IOAllowPowerChange(registration.connection, argument as isize);
        },
        SYSTEM_WILL_SLEEP => {
            registration.sleeper.will_sleep();
            unsafe { IOAllowPowerChange(registration.connection, argument as isize) };
        }
        SYSTEM_HAS_POWERED_ON => registration.sleeper.woke(),
        _ => {}
    }
}
