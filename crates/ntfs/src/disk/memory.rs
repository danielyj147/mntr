use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use super::device::BlockDevice;

pub struct MemoryDevice {
    bytes: Mutex<Vec<u8>>,
    block_size: u64,
}

impl MemoryDevice {
    pub fn new(size: usize, block_size: u64) -> Self {
        Self { bytes: Mutex::new(vec![0; size]), block_size }
    }
}

impl BlockDevice for MemoryDevice {
    fn block_size(&self) -> u64 {
        self.block_size
    }

    fn size(&self) -> u64 {
        self.bytes.lock().unwrap().len() as u64
    }

    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let bytes = self.bytes.lock().unwrap();
        let range = bounded(offset, buf.len(), bytes.len())?;
        buf.copy_from_slice(&bytes[range]);
        Ok(())
    }

    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        let mut bytes = self.bytes.lock().unwrap();
        let range = bounded(offset, buf.len(), bytes.len())?;
        bytes[range].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&self) -> io::Result<()> {
        Ok(())
    }
}

pub struct OverlayDevice {
    base: Arc<dyn BlockDevice>,
    blocks: Mutex<BTreeMap<u64, Box<[u8]>>>,
}

impl OverlayDevice {
    pub fn new(base: Arc<dyn BlockDevice>) -> Self {
        Self { base, blocks: Mutex::default() }
    }

    pub fn staged_blocks(&self) -> usize {
        self.blocks.lock().unwrap().len()
    }
}

impl BlockDevice for OverlayDevice {
    fn block_size(&self) -> u64 {
        self.base.block_size()
    }

    fn size(&self) -> u64 {
        self.base.size()
    }

    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        self.base.read_blocks(offset, buf)?;
        let block = self.block_size() as usize;
        let end = offset + buf.len() as u64;
        for (&at, data) in self.blocks.lock().unwrap().range(offset..end) {
            let from = (at - offset) as usize;
            buf[from..from + block].copy_from_slice(data);
        }
        Ok(())
    }

    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        let block = self.block_size() as usize;
        let mut blocks = self.blocks.lock().unwrap();
        for (i, chunk) in buf.chunks(block).enumerate() {
            blocks.insert(offset + (i * block) as u64, chunk.into());
        }
        Ok(())
    }

    fn flush(&self) -> io::Result<()> {
        Ok(())
    }
}

fn bounded(offset: u64, len: usize, size: usize) -> io::Result<std::ops::Range<usize>> {
    let start = offset as usize;
    match start.checked_add(len) {
        Some(end) if end <= size => Ok(start..end),
        _ => Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("access {offset}+{len} beyond device of {size} bytes"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::Disk;

    fn disk() -> (Arc<MemoryDevice>, Disk) {
        let device = Arc::new(MemoryDevice::new(8192, 512));
        (device.clone(), Disk::new(device))
    }

    fn raw(device: &MemoryDevice, offset: u64, len: usize) -> Vec<u8> {
        let mut out = vec![0; len];
        device.read_blocks(offset, &mut out).unwrap();
        out
    }

    #[test]
    fn staged_writes_are_visible_to_reads_but_not_to_the_device() {
        let (device, disk) = disk();
        disk.begin();
        disk.write(700, b"hello").unwrap();
        let mut seen = [0u8; 5];
        disk.read(700, &mut seen).unwrap();
        assert_eq!(&seen, b"hello");
        assert_eq!(raw(&device, 700, 5), vec![0; 5]);
        disk.discard();
        disk.read(700, &mut seen).unwrap();
        assert_eq!(seen, [0; 5]);
    }

    #[test]
    fn batches_place_newer_images_after_older_ones() {
        let (device, disk) = disk();
        disk.begin();
        disk.write(0, &[1; 512]).unwrap();
        disk.barrier();
        disk.write(1024, &[2; 512]).unwrap();
        disk.finish(false);
        disk.begin();
        disk.write(1024, &[3; 512]).unwrap();
        disk.barrier();
        disk.write(0, &[4; 512]).unwrap();
        disk.finish(false);
        let levels = disk.pending();
        assert_eq!(levels.len(), 3);
        assert_eq!(levels[0].writes, vec![(0, vec![1; 512])]);
        assert_eq!(levels[1].writes, vec![(1024, vec![3; 512])]);
        assert_eq!(levels[2].writes, vec![(0, vec![4; 512])]);
        assert_eq!(raw(&device, 0, 1), vec![0]);
        disk.begin();
        disk.write(4096, &[5; 512]).unwrap();
        disk.finish(true);
        assert_eq!(disk.pending().len(), 4);
        assert_eq!(disk.write_batch().unwrap(), 4);
        assert_eq!(raw(&device, 0, 1), vec![4]);
        assert_eq!(raw(&device, 1024, 1), vec![3]);
        assert_eq!(raw(&device, 4096, 1), vec![5]);
        assert!(disk.pending().is_empty());
    }

    #[test]
    fn phases_snapshot_each_barrier_and_coalesce_neighbours() {
        let (device, disk) = disk();
        disk.begin();
        disk.write(0, &[1; 1024]).unwrap();
        disk.barrier();
        disk.write(512, &[2; 10]).unwrap();
        disk.write(4096, &[3; 4]).unwrap();
        disk.finish(false);
        let phases = disk.pending();
        assert_eq!(phases.len(), 2);
        assert_eq!(phases[0].writes.len(), 1);
        assert_eq!(phases[0].writes[0].0, 0);
        assert_eq!(phases[0].writes[0].1, vec![1; 1024]);
        assert_eq!(phases[1].writes.iter().map(|w| w.0).collect::<Vec<_>>(), vec![512, 4096]);
        assert_eq!(&phases[1].writes[0].1[..12], &[2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1]);
        assert_eq!(raw(&device, 0, 4), vec![0; 4]);
        disk.apply(&phases).unwrap();
        assert_eq!(raw(&device, 510, 4), vec![1, 1, 2, 2]);
        assert_eq!(raw(&device, 4096, 5), vec![3, 3, 3, 3, 0]);
    }

    #[test]
    fn frozen_batches_stay_readable_while_new_writes_wait_behind_them() {
        let (device, disk) = disk();
        disk.begin();
        disk.write(0, &[1; 512]).unwrap();
        disk.finish(false);
        disk.freeze();
        assert!(disk.is_flushing());
        let mut seen = [0u8; 512];
        disk.read(0, &mut seen).unwrap();
        assert_eq!(seen, [1; 512]);
        disk.begin();
        disk.write_direct(2048, &[7; 512]).unwrap();
        disk.write(0, &[2; 512]).unwrap();
        disk.finish(false);
        assert_eq!(raw(&device, 2048, 1), vec![0], "a direct write during a flush must wait for the next batch");
        disk.read(0, &mut seen).unwrap();
        assert_eq!(seen, [2; 512]);
        assert_eq!(disk.write_frozen().unwrap(), 1);
        assert_eq!(raw(&device, 0, 1), vec![1]);
        assert_eq!(raw(&device, 2048, 1), vec![0]);
        assert_eq!(disk.write_batch().unwrap(), 1);
        assert_eq!(raw(&device, 0, 1), vec![2]);
        assert_eq!(raw(&device, 2048, 1), vec![7]);
        disk.begin();
        disk.write_direct(2048, &[8; 512]).unwrap();
        disk.finish(false);
        assert_eq!(raw(&device, 2048, 1), vec![8], "without a flush in progress direct writes go straight to the device");
    }

    #[test]
    fn overlay_device_shadows_its_base() {
        let base = Arc::new(MemoryDevice::new(4096, 512));
        base.write_blocks(0, &[9; 512]).unwrap();
        let overlay = OverlayDevice::new(base.clone());
        overlay.write_blocks(512, &[7; 512]).unwrap();
        let mut out = vec![0; 1024];
        overlay.read_blocks(0, &mut out).unwrap();
        assert_eq!(&out[..512], &[9; 512][..]);
        assert_eq!(&out[512..], &[7; 512][..]);
        assert_eq!(raw(&base, 512, 1), vec![0]);
    }
}
