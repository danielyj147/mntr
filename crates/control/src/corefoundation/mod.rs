use std::ffi::{CStr, c_char, c_void};

pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type CFArrayRef = *const c_void;
pub type CFRunLoopRef = *const c_void;
pub type CFRunLoopSourceRef = *const c_void;

const UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub static kCFRunLoopDefaultMode: CFStringRef;
    fn CFRelease(value: CFTypeRef);
    fn CFGetTypeID(value: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFDictionaryGetValue(dictionary: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFStringGetCString(string: CFStringRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFStringCreateWithBytes(allocator: *const c_void, bytes: *const u8, length: isize, encoding: u32, external: u8) -> CFStringRef;
    fn CFStringCreateMutableCopy(allocator: *const c_void, maximum: isize, string: CFStringRef) -> CFStringRef;
    fn CFStringNormalize(string: CFStringRef, form: isize);
    fn CFStringGetLength(string: CFStringRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    pub fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    pub fn CFRunLoopRun();
    pub fn CFRunLoopRunInMode(mode: CFStringRef, seconds: f64, return_after_source_handled: u8) -> i32;
    pub fn CFRunLoopAddSource(run_loop: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
}

pub struct Owned(CFTypeRef);

impl Owned {
    pub fn new(value: CFTypeRef) -> Option<Self> {
        (!value.is_null()).then_some(Self(value))
    }

    pub fn get(&self) -> CFTypeRef {
        self.0
    }

    pub fn into_raw(self) -> CFTypeRef {
        let raw = self.0;
        std::mem::forget(self);
        raw
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

pub fn string(text: &str) -> Owned {
    let raw = unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0) };
    Owned::new(raw).expect("CFStringCreateWithBytes failed")
}

const NORMALIZATION_FORM_C: isize = 2;

pub fn nfc(text: &str) -> String {
    let original = string(text);
    let Some(copy) = Owned::new(unsafe { CFStringCreateMutableCopy(std::ptr::null(), 0, original.get()) }) else { return text.to_string() };
    unsafe { CFStringNormalize(copy.get(), NORMALIZATION_FORM_C) };
    let size = unsafe { CFStringGetMaximumSizeForEncoding(CFStringGetLength(copy.get()), UTF8) } + 1;
    let mut buffer = vec![0 as c_char; size.max(1) as usize];
    match unsafe { CFStringGetCString(copy.get(), buffer.as_mut_ptr(), buffer.len() as isize, UTF8) } {
        0 => text.to_string(),
        _ => unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().into_owned(),
    }
}

pub(crate) fn text_value(dictionary: CFDictionaryRef, key: CFStringRef) -> Option<String> {
    if dictionary.is_null() {
        return None;
    }
    let value = unsafe { CFDictionaryGetValue(dictionary, key) };
    if value.is_null() || unsafe { CFGetTypeID(value) != CFStringGetTypeID() } {
        return None;
    }
    let mut buffer = vec![0 as c_char; 1024];
    let converted = unsafe { CFStringGetCString(value, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) };
    (converted != 0).then(|| unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().into_owned())
}

pub(crate) fn has_value(dictionary: CFDictionaryRef, key: CFStringRef) -> bool {
    !dictionary.is_null() && unsafe { !CFDictionaryGetValue(dictionary, key).is_null() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_decomposed_names() {
        assert_eq!(nfc("Cafe\u{301} 한글"), "Café 한글");
        assert_eq!(nfc("plain.txt"), "plain.txt");
    }
}
