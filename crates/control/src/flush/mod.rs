use std::fs::OpenOptions;
use std::io;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

const SYNCHRONIZE: std::ffi::c_ulong = 0x8018_6416;

#[repr(C)]
#[derive(Default)]
struct Synchronize {
    offset: u64,
    length: u64,
    options: u32,
    reserved: [u8; 4],
}

unsafe extern "C" {
    fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
}

pub fn synchronize(id: &str) -> io::Result<Duration> {
    let device = OpenOptions::new().read(true).write(true).open(format!("/dev/r{id}"))?;
    let mut request = Synchronize::default();
    let started = Instant::now();
    if unsafe { ioctl(device.as_raw_fd(), SYNCHRONIZE, &mut request as *mut Synchronize) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(started.elapsed())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_matches_the_kernel_layout() {
        assert_eq!(std::mem::size_of::<Synchronize>(), 24);
        assert_eq!(SYNCHRONIZE, 0x8000_0000 | (24 << 16) | ((b'd' as std::ffi::c_ulong) << 8) | 22);
    }
}
