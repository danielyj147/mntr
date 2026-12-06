mod frees;
mod limits;

pub use frees::{DeferredFree, Frees};
pub use limits::BatchLimits;

pub type SyncObserver = Box<dyn Fn(usize, Duration, SyncReason) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncReason {
    Requested,
    BatchFull,
}

use std::time::{Duration, Instant};

use crate::Volume;
use crate::data::Stream;
use crate::disk::Phase;
use crate::error::{Error, Result, corrupt};
use crate::mft::{AttributeType, FileRecord, well_known};

impl Volume {
    pub fn transaction<T>(&self, operation: impl FnOnce(&Volume) -> Result<T>) -> Result<T> {
        let _writer = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        let value = self.run_operation(operation, false)?;
        let state = self.disk.batch_state();
        let limits = *self.limits.lock().unwrap_or_else(|p| p.into_inner());
        if state.levels >= limits.levels || state.bytes >= limits.bytes || state.age_seconds >= limits.age_seconds {
            self.sync_locked(SyncReason::BatchFull)?;
        }
        Ok(value)
    }

    pub fn wait_for_running_flush(&self) {
        if self.disk.is_flushing() {
            drop(self.flush_turn.lock().unwrap_or_else(|p| p.into_inner()));
        }
    }

    pub fn sync(&self) -> Result<usize> {
        let started = Instant::now();
        self.wait_for_running_flush();
        let writer = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        let turn = self.flush_turn.lock().unwrap_or_else(|p| p.into_inner());
        let leftover = self.disk.write_frozen()?;
        self.release_deferred()?;
        self.disk.freeze();
        self.reload_mft()?;
        drop(writer);
        let levels = leftover + self.disk.write_frozen()?;
        drop(turn);
        self.observe(levels, started, SyncReason::Requested);
        Ok(levels)
    }

    pub fn observe_syncs(&self, observer: SyncObserver) {
        *self.sync_observer.lock().unwrap_or_else(|p| p.into_inner()) = Some(observer);
    }

    pub fn prepare_sync(&self) -> Result<Vec<Phase>> {
        let _writer = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        self.release_deferred()?;
        Ok(self.disk.pending())
    }

    pub fn set_batch_limits(&self, limits: BatchLimits) {
        *self.limits.lock().unwrap_or_else(|p| p.into_inner()) = limits;
    }

    pub fn sync_would_free_space(&self, error: &Error) -> bool {
        matches!(error, Error::NoSpace(_)) && self.deferred_frees() > 0
    }

    pub fn deferred_frees(&self) -> usize {
        self.frees.lock().unwrap_or_else(|p| p.into_inner()).pending()
    }

    fn sync_locked(&self, reason: SyncReason) -> Result<usize> {
        let started = Instant::now();
        let _turn = self.flush_turn.lock().unwrap_or_else(|p| p.into_inner());
        let leftover = self.disk.write_frozen()?;
        self.release_deferred()?;
        let levels = leftover + self.disk.write_batch()?;
        self.reload_mft()?;
        self.observe(levels, started, reason);
        Ok(levels)
    }

    fn observe(&self, levels: usize, started: Instant, reason: SyncReason) {
        if let Some(observe) = self.sync_observer.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            observe(levels, started.elapsed(), reason);
        }
    }

    fn release_deferred(&self) -> Result<()> {
        let frees = self.frees.lock().unwrap_or_else(|p| p.into_inner()).take_batch();
        if frees.is_empty() {
            return Ok(());
        }
        self.run_operation(|v| v.release_now(&frees), true)
    }

    fn run_operation<T>(&self, operation: impl FnOnce(&Volume) -> Result<T>, terminal: bool) -> Result<T> {
        let cursor = *self.cluster_cursor.lock().unwrap_or_else(|p| p.into_inner());
        self.frees.lock().unwrap_or_else(|p| p.into_inner()).begin();
        self.begin_space_operation();
        self.disk.begin();
        let outcome = operation(self);
        match &outcome {
            Ok(_) => {
                self.disk.finish(terminal);
                self.frees.lock().unwrap_or_else(|p| p.into_inner()).keep();
                self.finish_space_operation(true);
            }
            Err(_) => {
                self.disk.discard();
                self.frees.lock().unwrap_or_else(|p| p.into_inner()).drop_operation();
                self.finish_space_operation(false);
                self.forget_largest_free();
                *self.cluster_cursor.lock().unwrap_or_else(|p| p.into_inner()) = cursor;
            }
        }
        self.reload_mft()?;
        outcome
    }

    pub fn barrier(&self) {
        self.disk.barrier();
    }

    pub fn record_extents(&self, number: u64) -> Result<Vec<(u64, u64)>> {
        let Stream::NonResident(layout) = self.mft_stream() else {
            return corrupt("$MFT data is resident");
        };
        layout.disk_extents(self.cluster_size(), number * self.record_size(), self.record_size())
    }

    pub fn write_record(&self, record: &FileRecord) -> Result<()> {
        let bytes = record.to_disk()?;
        for (offset, length) in self.record_extents(well_known::MFT)? {
            self.disk.depend_on(offset, length);
        }
        let offset = record.number * self.record_size();
        let Stream::NonResident(layout) = self.mft_stream() else {
            return corrupt("$MFT data is resident");
        };
        layout.write_plain(&self.disk, self.cluster_size(), offset, &bytes)?;
        let mirror = self.inode(well_known::MFT_MIRROR)?;
        if let Some(Stream::NonResident(mirror)) = mirror.stream(AttributeType::DATA, &[])?
            && offset + bytes.len() as u64 <= mirror.data_size
        {
            mirror.write_plain(&self.disk, self.cluster_size(), offset, &bytes)?;
        }
        Ok(())
    }
}
