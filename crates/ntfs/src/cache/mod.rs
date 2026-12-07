use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::disk::BlockDevice;

const PAGE: u64 = 4096;
const LARGEST_CACHED_READ: usize = 64 * 1024;
const WINDOW_PAGES: u64 = 16;
const PREFETCH_CHUNK_PAGES: usize = 256;

pub const DEFAULT_CACHE_BYTES: usize = 128 << 20;

struct Slot {
    page: u64,
    data: Box<[u8]>,
    referenced: bool,
}

struct Pages {
    slots: Vec<Slot>,
    index: HashMap<u64, usize>,
    hand: usize,
    capacity: usize,
}

impl Pages {
    fn copy_out(&mut self, page: u64, into: &mut [u8], from: usize) -> bool {
        let Some(&slot) = self.index.get(&page) else { return false };
        let slot = &mut self.slots[slot];
        slot.referenced = true;
        into.copy_from_slice(&slot.data[from..from + into.len()]);
        true
    }

    fn insert(&mut self, page: u64, data: &[u8]) {
        if let Some(&slot) = self.index.get(&page) {
            self.slots[slot].data.copy_from_slice(data);
            self.slots[slot].referenced = true;
            return;
        }
        if self.slots.len() < self.capacity {
            self.index.insert(page, self.slots.len());
            self.slots.push(Slot { page, data: data.into(), referenced: true });
            return;
        }
        loop {
            let slot = &mut self.slots[self.hand];
            if slot.referenced {
                slot.referenced = false;
                self.hand = (self.hand + 1) % self.capacity;
                continue;
            }
            self.index.remove(&slot.page);
            slot.page = page;
            slot.data.copy_from_slice(data);
            slot.referenced = true;
            self.index.insert(page, self.hand);
            self.hand = (self.hand + 1) % self.capacity;
            return;
        }
    }

    fn patch(&mut self, offset: u64, data: &[u8]) {
        let end = offset + data.len() as u64;
        for page in offset / PAGE..end.div_ceil(PAGE) {
            let Some(&slot) = self.index.get(&page) else { continue };
            let (page_start, page_end) = (page * PAGE, (page + 1) * PAGE);
            let (from, to) = (offset.max(page_start), end.min(page_end));
            self.slots[slot].data[(from - page_start) as usize..(to - page_start) as usize].copy_from_slice(&data[(from - offset) as usize..(to - offset) as usize]);
        }
    }
}

pub struct CachedDevice {
    inner: Arc<dyn BlockDevice>,
    pages: Mutex<Pages>,
    writes: AtomicU64,
}

impl CachedDevice {
    pub fn new(inner: Arc<dyn BlockDevice>, bytes: usize) -> Self {
        let capacity = (bytes / PAGE as usize).max(1);
        Self { inner, pages: Mutex::new(Pages { slots: Vec::new(), index: HashMap::new(), hand: 0, capacity }), writes: AtomicU64::new(0) }
    }

    fn pages(&self) -> MutexGuard<'_, Pages> {
        self.pages.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl BlockDevice for CachedDevice {
    fn block_size(&self) -> u64 {
        self.inner.block_size()
    }

    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if offset.checked_add(buf.len() as u64).is_none_or(|end| end > self.inner.size()) {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("read of {} bytes at {offset} beyond the end of the device", buf.len())));
        }
        if buf.is_empty() || buf.len() > LARGEST_CACHED_READ || self.inner.block_size() > PAGE {
            return self.inner.read_blocks(offset, buf);
        }
        let end = offset + buf.len() as u64;
        let mut missing: Vec<u64> = Vec::new();
        {
            let mut pages = self.pages();
            for page in offset / PAGE..end.div_ceil(PAGE) {
                let (from, to) = ((page * PAGE).max(offset), ((page + 1) * PAGE).min(end));
                let target = &mut buf[(from - offset) as usize..(to - offset) as usize];
                if !pages.copy_out(page, target, (from - page * PAGE) as usize) {
                    missing.push(page);
                }
            }
        }
        let mut run_start = 0;
        while run_start < missing.len() {
            let mut run_end = run_start + 1;
            while run_end < missing.len() && missing[run_end] == missing[run_end - 1] + 1 {
                run_end += 1;
            }
            let (wanted_first, wanted_last) = (missing[run_start], missing[run_end - 1]);
            let pages_on_device = self.inner.size().div_ceil(PAGE);
            let first = wanted_first - wanted_first % WINDOW_PAGES;
            let last = (wanted_last - wanted_last % WINDOW_PAGES + WINDOW_PAGES - 1).min(pages_on_device - 1);
            let start = first * PAGE;
            let length = (((last + 1) * PAGE).min(self.inner.size()) - start) as usize;
            let mut span = vec![0u8; ((last - first + 1) * PAGE) as usize];
            let epoch = self.writes.load(Ordering::SeqCst);
            self.inner.read_blocks(start, &mut span[..length])?;
            let (from, to) = (start.max(offset), (start + length as u64).min(end));
            buf[(from - offset) as usize..(to - offset) as usize].copy_from_slice(&span[(from - start) as usize..(to - start) as usize]);
            let mut pages = self.pages();
            if self.writes.load(Ordering::SeqCst) == epoch {
                for (index, page) in (first..=last).enumerate() {
                    pages.insert(page, &span[index * PAGE as usize..(index + 1) * PAGE as usize]);
                }
            }
            run_start = run_end;
        }
        Ok(())
    }

    fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        let outcome = self.inner.write_blocks(offset, buf);
        self.pages().patch(offset, buf);
        outcome
    }

    fn flush(&self) -> io::Result<()> {
        self.inner.flush()
    }

    fn prefetch(&self, offset: u64, length: u64) -> io::Result<()> {
        let pages_on_device = self.inner.size().div_ceil(PAGE);
        let (first, end) = (offset / PAGE, (offset + length).div_ceil(PAGE).min(pages_on_device));
        let missing: Vec<u64> = {
            let pages = self.pages();
            (first..end).filter(|page| !pages.index.contains_key(page)).collect()
        };
        let mut run_start = 0;
        while run_start < missing.len() {
            let mut run_end = run_start + 1;
            while run_end < missing.len() && missing[run_end] == missing[run_end - 1] + 1 && run_end - run_start < PREFETCH_CHUNK_PAGES {
                run_end += 1;
            }
            let (from, to) = (missing[run_start], missing[run_end - 1] + 1);
            let mut span = vec![0u8; ((to - from) * PAGE) as usize];
            let readable = ((to * PAGE).min(self.inner.size()) - from * PAGE) as usize;
            let epoch = self.writes.load(Ordering::SeqCst);
            self.inner.read_blocks(from * PAGE, &mut span[..readable])?;
            let mut pages = self.pages();
            if self.writes.load(Ordering::SeqCst) == epoch {
                for (index, page) in (from..to).enumerate() {
                    pages.insert(page, &span[index * PAGE as usize..(index + 1) * PAGE as usize]);
                }
            }
            run_start = run_end;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::MemoryDevice;

    fn next(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    #[test]
    fn matches_an_uncached_disk_under_random_reads_and_writes() {
        let size = 1 << 20;
        let reference = MemoryDevice::new(size, 512);
        let backing: Arc<dyn BlockDevice> = Arc::new(MemoryDevice::new(size, 512));
        let cached = CachedDevice::new(backing, 64 * PAGE as usize);
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for round in 0..20_000 {
            let blocks = 1 + next(&mut seed) % 24;
            let offset = (next(&mut seed) % (size as u64 / 512 - blocks)) * 512;
            let length = (blocks * 512) as usize;
            if round % 3 == 0 {
                let data: Vec<u8> = (0..length).map(|_| next(&mut seed) as u8).collect();
                reference.write_blocks(offset, &data).unwrap();
                cached.write_blocks(offset, &data).unwrap();
            } else {
                let (mut expected, mut got) = (vec![0u8; length], vec![0u8; length]);
                reference.read_blocks(offset, &mut expected).unwrap();
                cached.read_blocks(offset, &mut got).unwrap();
                assert_eq!(got, expected, "round {round}: read of {length} bytes at {offset}");
            }
        }
        assert!(cached.pages().slots.len() <= 64);
    }

    #[test]
    fn prefetched_spans_serve_later_reads_and_stay_coherent() {
        let backing: Arc<dyn BlockDevice> = Arc::new(MemoryDevice::new(1 << 20, 512));
        backing.write_blocks(40960, &[7u8; 8192]).unwrap();
        let cached = CachedDevice::new(backing, 1 << 20);
        cached.prefetch(40000, 9000).unwrap();
        cached.write_blocks(45056, &[9u8; 512]).unwrap();
        let mut got = vec![0u8; 8192];
        cached.read_blocks(40960, &mut got).unwrap();
        assert_eq!(&got[..4096], &[7u8; 4096][..]);
        assert_eq!(&got[4096..4608], &[9u8; 512][..]);
        assert_eq!(&got[4608..], &[7u8; 3584][..]);
    }

    #[test]
    fn refuses_reads_beyond_the_device_instead_of_allocating_for_them() {
        let backing: Arc<dyn BlockDevice> = Arc::new(MemoryDevice::new(1 << 20, 512));
        let cached = CachedDevice::new(backing, 1 << 20);
        let mut record = vec![0u8; 1024];
        assert!(cached.read_blocks(u64::MAX - 511, &mut record).is_err());
        assert!(cached.read_blocks(1 << 40, &mut record).is_err());
        assert!(cached.read_blocks((1 << 20) - 512, &mut record).is_err());
        assert!(cached.read_blocks((1 << 20) - 1024, &mut record).is_ok());
    }

    #[test]
    fn serves_repeated_metadata_reads_without_touching_the_device() {
        struct Counting(MemoryDevice, AtomicU64);
        impl BlockDevice for Counting {
            fn block_size(&self) -> u64 {
                self.0.block_size()
            }
            fn size(&self) -> u64 {
                self.0.size()
            }
            fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
                self.1.fetch_add(1, Ordering::SeqCst);
                self.0.read_blocks(offset, buf)
            }
            fn write_blocks(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
                self.0.write_blocks(offset, buf)
            }
            fn flush(&self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let counting = Arc::new(Counting(MemoryDevice::new(1 << 20, 512), AtomicU64::new(0)));
        let cached = CachedDevice::new(counting.clone(), 1 << 20);
        let mut record = vec![0u8; 1024];
        for _ in 0..100 {
            cached.read_blocks(8192, &mut record).unwrap();
        }
        assert_eq!(counting.1.load(Ordering::SeqCst), 1);
    }
}
