use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::Path;

pub trait BlockDevice: Send + Sync {
    fn block_size(&self) -> u64;
    fn size(&self) -> u64;
    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()>;
    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()>;
    fn flush(&self) -> io::Result<()>;

    fn prefetch(&self, _offset: u64, _length: u64) -> io::Result<()> {
        Ok(())
    }
}

pub struct FileDevice {
    file: File,
    block_size: u64,
    size: u64,
}

const DKIOCGETBLOCKSIZE: u64 = 0x4004_6418;
const DKIOCGETBLOCKCOUNT: u64 = 0x4008_6419;
const DKIOCSYNCHRONIZECACHE: u64 = 0x2000_6416;
const UNSUPPORTED_IOCTL: i32 = 25;

unsafe extern "C" {
    fn ioctl(fd: i32, request: u64, ...) -> i32;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadOnly,
    WriteImage,
    WriteDevice,
}

impl FileDevice {
    pub fn open(path: &Path, access: Access) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(access != Access::ReadOnly).open(path)?;
        let metadata = file.metadata()?;
        if metadata.is_file() {
            return Ok(Self { size: metadata.len(), file, block_size: 512 });
        }
        if access == Access::WriteImage {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is a device node; writing devices requires Access::WriteDevice", path.display())));
        }
        let fd = file.as_raw_fd();
        let mut block_size: u32 = 0;
        let mut block_count: u64 = 0;
        unsafe {
            if ioctl(fd, DKIOCGETBLOCKSIZE, &mut block_size as *mut u32) != 0 || ioctl(fd, DKIOCGETBLOCKCOUNT, &mut block_count as *mut u64) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(Self { file, block_size: block_size as u64, size: block_size as u64 * block_count })
    }
}

impl BlockDevice for FileDevice {
    fn block_size(&self) -> u64 {
        self.block_size
    }

    fn size(&self) -> u64 {
        self.size
    }

    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.file.read_exact_at(buf, offset)
    }

    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        self.file.write_all_at(buf, offset)
    }

    fn flush(&self) -> io::Result<()> {
        if self.file.metadata()?.is_file() {
            return self.file.sync_all();
        }
        if unsafe { ioctl(self.file.as_raw_fd(), DKIOCSYNCHRONIZECACHE, 0u64) } == 0 {
            return Ok(());
        }
        let failure = io::Error::last_os_error();
        match failure.raw_os_error() {
            Some(UNSUPPORTED_IOCTL) => self.file.sync_all(),
            _ => Err(failure),
        }
    }
}
