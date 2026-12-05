use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, ThreadId};

use super::batch::{Batch, Image, Phase, Placed};
use super::device::BlockDevice;

const CHUNK: u64 = 512;

struct Operation {
    owner: ThreadId,
    blocks: BTreeMap<u64, Box<[u8]>>,
    settled: BTreeMap<u64, Image>,
    dirty: BTreeSet<u64>,
    unordered: BTreeSet<u64>,
    unordered_mode: bool,
    dependencies: BTreeSet<u64>,
    phases: Vec<Placed>,
}

#[derive(Default)]
struct Staging {
    operation: Option<Operation>,
    batch: Batch,
    direct_unflushed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatchState {
    pub levels: usize,
    pub bytes: u64,
    pub age_seconds: f64,
}

#[derive(Clone)]
pub struct Disk {
    device: Arc<dyn BlockDevice>,
    staging: Arc<Mutex<Staging>>,
}

impl Disk {
    pub fn prefetch(&self, offset: u64, length: u64) -> io::Result<()> {
        self.device.prefetch(offset, length)
    }

    pub fn new(device: Arc<dyn BlockDevice>) -> Self {
        Self { device, staging: Arc::default() }
    }

    pub fn size(&self) -> u64 {
        self.device.size()
    }

    pub fn block_size(&self) -> u64 {
        self.device.block_size()
    }

    pub fn read(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let (start, end) = self.aligned_span(offset, buf.len());
        let aligned = start == offset && end == offset + buf.len() as u64;
        let staging = self.staging();
        let own = staging.operation.as_ref().filter(|op| op.owner == thread::current().id());
        if aligned && own.is_none_or(|op| op.blocks.is_empty()) && !staging.batch.has_latest() {
            drop(staging);
            return self.device.read_blocks(offset, buf);
        }
        let mut span = vec![0u8; (end - start) as usize];
        self.device.read_blocks(start, &mut span)?;
        let block = self.block_size() as usize;
        for (&at, data) in staging.batch.latest_in(start, end) {
            let from = (at - start) as usize;
            span[from..from + block].copy_from_slice(data);
        }
        if let Some(op) = own {
            for (&at, data) in op.blocks.range(start..end) {
                let from = (at - start) as usize;
                span[from..from + block].copy_from_slice(data);
            }
        }
        let skip = (offset - start) as usize;
        buf.copy_from_slice(&span[skip..skip + buf.len()]);
        Ok(())
    }

    pub fn write(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        let (start, end) = self.aligned_span(offset, buf.len());
        if self.is_staging() {
            return self.stage(start, end, offset, buf);
        }
        if start == offset && end == offset + buf.len() as u64 {
            return self.device.write_blocks(offset, buf);
        }
        let mut span = vec![0u8; (end - start) as usize];
        self.device.read_blocks(start, &mut span)?;
        let skip = (offset - start) as usize;
        span[skip..skip + buf.len()].copy_from_slice(buf);
        self.device.write_blocks(start, &span)
    }

    pub fn flush(&self) -> io::Result<()> {
        self.device.flush()
    }

    pub fn write_direct(&self, offset: u64, buf: &[u8]) -> io::Result<()> {
        let (start, end) = self.aligned_span(offset, buf.len());
        {
            let mut staging = self.staging();
            let in_batch = staging.batch.latest_in(start, end).next().is_some();
            let in_operation = staging.operation.as_ref().is_some_and(|op| op.blocks.range(start..end).next().is_some());
            if in_batch || in_operation {
                drop(staging);
                return self.write(offset, buf);
            }
            staging.direct_unflushed = true;
        }
        if start == offset && end == offset + buf.len() as u64 {
            return self.device.write_blocks(offset, buf);
        }
        let block = self.block_size() as usize;
        let mut span = vec![0u8; (end - start) as usize];
        self.device.read_blocks(start, &mut span[..block])?;
        let tail = span.len() - block;
        self.device.read_blocks(end - block as u64, &mut span[tail..])?;
        let skip = (offset - start) as usize;
        span[skip..skip + buf.len()].copy_from_slice(buf);
        self.device.write_blocks(start, &span)
    }

    pub fn is_staging(&self) -> bool {
        self.staging().operation.as_ref().is_some_and(|op| op.owner == thread::current().id())
    }

    pub fn begin(&self) {
        let mut staging = self.staging();
        assert!(staging.operation.is_none(), "nested disk operation");
        staging.operation = Some(Operation {
            owner: thread::current().id(),
            blocks: BTreeMap::new(),
            settled: BTreeMap::new(),
            dirty: BTreeSet::new(),
            unordered: BTreeSet::new(),
            unordered_mode: false,
            dependencies: BTreeSet::new(),
            phases: Vec::new(),
        });
    }

    pub fn depend_on(&self, offset: u64, length: u64) {
        let start = offset / CHUNK * CHUNK;
        let end = (offset + length).div_ceil(CHUNK) * CHUNK;
        let mut staging = self.staging();
        if let Some(op) = staging.operation.as_mut().filter(|op| !op.unordered_mode) {
            op.dependencies.extend((start..end).step_by(CHUNK as usize));
        }
    }

    pub fn unordered<T>(&self, writes: impl FnOnce() -> T) -> T {
        let previous = self.set_unordered_mode(true);
        let value = writes();
        self.set_unordered_mode(previous);
        value
    }

    fn set_unordered_mode(&self, on: bool) -> bool {
        let mut staging = self.staging();
        match staging.operation.as_mut() {
            Some(op) => std::mem::replace(&mut op.unordered_mode, on),
            None => false,
        }
    }

    pub fn barrier(&self) {
        let mut staging = self.staging();
        let Some(op) = staging.operation.as_mut() else { return };
        if op.dirty.is_empty() {
            return;
        }
        let dirty = std::mem::take(&mut op.dirty);
        for at in &dirty {
            op.unordered.remove(at);
        }
        let mut changed = BTreeSet::new();
        let mut blocks = BTreeMap::new();
        for at in dirty {
            let image = Image::from(&op.blocks[&at][..]);
            let before = &op.settled[&at];
            changed.extend((0..image.len()).step_by(CHUNK as usize).filter(|&i| image[i..i + CHUNK as usize] != before[i..i + CHUNK as usize]).map(|i| at + i as u64));
            op.settled.insert(at, image.clone());
            blocks.insert(at, image);
        }
        op.phases.push(Placed { blocks, after: std::mem::take(&mut op.dependencies), changed });
    }

    pub fn finish(&self, terminal: bool) {
        self.barrier();
        let mut staging = self.staging();
        if let Some(op) = staging.operation.take() {
            staging.batch.merge(op.phases, terminal);
            for at in op.unordered {
                staging.batch.place_unordered(at, Image::from(&op.blocks[&at][..]));
            }
        }
    }

    pub fn discard(&self) {
        self.staging().operation = None;
    }

    pub fn batch_state(&self) -> BatchState {
        let staging = self.staging();
        BatchState { levels: staging.batch.levels(), bytes: staging.batch.bytes(), age_seconds: staging.batch.age_seconds() }
    }

    pub fn pending(&self) -> Vec<Phase> {
        self.staging().batch.phases()
    }

    pub fn write_batch(&self) -> io::Result<usize> {
        let phases = self.pending();
        if std::mem::take(&mut self.staging().direct_unflushed) {
            self.device.flush()?;
        }
        self.apply(&phases)?;
        self.staging().batch = Batch::default();
        Ok(phases.len())
    }

    pub fn apply(&self, phases: &[Phase]) -> io::Result<()> {
        for phase in phases {
            for (at, data) in &phase.writes {
                self.device.write_blocks(*at, data)?;
            }
            self.device.flush()?;
        }
        Ok(())
    }

    fn stage(&self, start: u64, end: u64, offset: u64, buf: &[u8]) -> io::Result<()> {
        let block = self.block_size();
        let mut staging = self.staging();
        let staging = &mut *staging;
        let op = staging.operation.as_mut().expect("staging without an operation");
        let mut at = start;
        while at < end {
            if !op.blocks.contains_key(&at) {
                let fresh = match staging.batch.latest(at) {
                    Some(image) => Box::from(&image[..]),
                    None => {
                        let mut fresh = vec![0u8; block as usize].into_boxed_slice();
                        self.device.read_blocks(at, &mut fresh)?;
                        fresh
                    }
                };
                op.settled.insert(at, Image::from(&fresh[..]));
                op.blocks.insert(at, fresh);
            }
            let data = op.blocks.get_mut(&at).expect("staged block present");
            let lo = offset.max(at);
            let hi = (offset + buf.len() as u64).min(at + block);
            data[(lo - at) as usize..(hi - at) as usize].copy_from_slice(&buf[(lo - offset) as usize..(hi - offset) as usize]);
            if op.unordered_mode && !op.dirty.contains(&at) {
                op.unordered.insert(at);
            } else {
                op.dirty.insert(at);
            }
            at += block;
        }
        Ok(())
    }

    fn staging(&self) -> MutexGuard<'_, Staging> {
        self.staging.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn aligned_span(&self, offset: u64, len: usize) -> (u64, u64) {
        let block = self.block_size();
        let start = offset / block * block;
        let end = (offset + len as u64).div_ceil(block) * block;
        (start, end)
    }
}
