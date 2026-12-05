use std::ffi::c_void;
use std::io;

use ntfs::disk::BlockDevice;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MntrDevice {
    pub context: *mut c_void,
    pub block_size: u64,
    pub size: u64,
    pub read: extern "C" fn(*mut c_void, u64, *mut u8, u64) -> i32,
    pub write: extern "C" fn(*mut c_void, u64, *const u8, u64) -> i32,
    pub flush: extern "C" fn(*mut c_void) -> i32,
}

pub struct CallbackDevice(MntrDevice);

unsafe impl Send for CallbackDevice {}
unsafe impl Sync for CallbackDevice {}

impl CallbackDevice {
    pub fn new(device: MntrDevice) -> Self {
        Self(device)
    }
}

fn status(code: i32) -> io::Result<()> {
    match code {
        0 => Ok(()),
        errno => Err(io::Error::from_raw_os_error(errno)),
    }
}

impl BlockDevice for CallbackDevice {
    fn block_size(&self) -> u64 {
        self.0.block_size
    }

    fn size(&self) -> u64 {
        self.0.size
    }

    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        status((self.0.read)(self.0.context, offset, buf.as_mut_ptr(), buf.len() as u64))
    }

    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        status((self.0.write)(self.0.context, offset, buf.as_ptr(), buf.len() as u64))
    }

    fn flush(&self) -> io::Result<()> {
        status((self.0.flush)(self.0.context))
    }
}
