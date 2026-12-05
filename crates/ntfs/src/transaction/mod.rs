mod frees;
mod limits;

pub use frees::{DeferredFree, Frees};
pub use limits::BatchLimits;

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
            self.sync_locked()?;
        }
        Ok(value)
    }

    pub fn sync(&self) -> Result<usize> {
        let _writer = self.writer.lock().unwrap_or_else(|p| p.into_inner());
        self.sync_locked()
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

    fn sync_locked(&self) -> Result<usize> {
        self.release_deferred()?;
        let levels = self.disk.write_batch()?;
        self.reload_mft()?;
        Ok(levels)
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
