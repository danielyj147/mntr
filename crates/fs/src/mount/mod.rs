use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use ntfs::Volume;
use ntfs::cache::{CachedDevice, DEFAULT_CACHE_BYTES};
use ntfs::disk::BlockDevice;
use ntfs::session::Session;

use crate::errors::{FsError, FsResult};
use crate::flush::{Durability, Flusher, Flushing};
use crate::readahead::{PrefetchObserver, Prefetcher, Readahead};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ReadWrite,
    ReadOnly,
}

#[derive(Debug, Clone)]
pub struct MountReport {
    pub writable: bool,
    pub reason: Option<String>,
    pub repaired: usize,
    pub left_for_chkdsk: usize,
}

pub(crate) struct Shared {
    pub volume: Volume,
    gate: RwLock<()>,
    pub session: Option<Session>,
    pub flushing: Flushing,
    pub readahead: Readahead,
}

pub struct Filesystem {
    pub(crate) shared: Arc<Shared>,
    flusher: Option<Flusher>,
    prefetcher: Option<Prefetcher>,
}

impl Filesystem {
    pub fn mount(device: Arc<dyn BlockDevice>, mode: Mode) -> FsResult<(Self, MountReport)> {
        let volume = Volume::open(Arc::new(CachedDevice::new(device, DEFAULT_CACHE_BYTES)))?;
        let mut report = MountReport { writable: false, reason: None, repaired: 0, left_for_chkdsk: 0 };
        let session = match mode {
            Mode::ReadOnly => {
                report.reason = Some("mounted read-only on request".into());
                None
            }
            Mode::ReadWrite => match volume.begin_session() {
                Ok(session) => {
                    report.writable = true;
                    report.repaired = session.repaired;
                    report.left_for_chkdsk = session.left_for_chkdsk;
                    Some(session)
                }
                Err(ntfs::Error::ReadOnly(reason)) => {
                    report.reason = Some(reason);
                    None
                }
                Err(e) => return Err(e.into()),
            },
        };
        volume.free_clusters_now()?;
        volume.set_batch_limits(crate::flush::HARD_LIMITS);
        let shared = Arc::new(Shared { volume, gate: RwLock::new(()), session, flushing: Flushing::default(), readahead: Readahead::default() });
        let flusher = shared.session.is_some().then(|| Flusher::start(shared.clone()));
        let prefetcher = Some(Prefetcher::start(shared.clone()));
        Ok((Self { shared, flusher, prefetcher }, report))
    }

    pub fn serial(&self) -> u64 {
        self.shared.volume.boot.serial
    }

    pub fn is_writable(&self) -> bool {
        self.shared.session.is_some()
    }

    pub fn sync(&self) -> FsResult<()> {
        if self.shared.session.is_none() {
            return Err(FsError::ReadOnly("volume is mounted read-only".into()));
        }
        let outcome = self.shared.volume.sync();
        self.shared.flushing.record(&outcome);
        outcome?;
        Ok(())
    }

    pub fn set_durability(&self, durability: Durability) {
        *self.shared.flushing.durability.lock().unwrap_or_else(|p| p.into_inner()) = durability;
    }

    pub fn durability(&self) -> Durability {
        self.shared.flushing.durability()
    }

    pub fn commit(&self) -> FsResult<()> {
        match self.durability() {
            Durability::OnCommit => self.sync(),
            Durability::Within(_) => self.shared.flushing.healthy(),
        }
    }

    pub fn healthy(&self) -> FsResult<()> {
        self.shared.flushing.healthy()
    }

    pub fn observe_syncs(&self, observer: ntfs::transaction::SyncObserver) {
        self.shared.volume.observe_syncs(observer);
    }

    pub fn flush_failure(&self) -> Option<String> {
        self.shared.flushing.failure()
    }

    pub fn observe_prefetch(&self, observer: PrefetchObserver) {
        self.shared.readahead.observe(observer);
    }

    pub fn prefetch_hits(&self) -> u64 {
        self.shared.readahead.hits()
    }

    pub fn unmount(mut self) -> FsResult<()> {
        if let Some(prefetcher) = self.prefetcher.take() {
            prefetcher.stop();
        }
        if let Some(flusher) = self.flusher.take() {
            flusher.stop();
        }
        let _writer = self.shared.gate.write().unwrap_or_else(|p| p.into_inner());
        if let Some(session) = &self.shared.session {
            self.shared.volume.end_session(session)?;
        }
        Ok(())
    }
}

impl Drop for Filesystem {
    fn drop(&mut self) {
        if let Some(prefetcher) = self.prefetcher.take() {
            prefetcher.stop();
        }
        if let Some(flusher) = self.flusher.take() {
            flusher.stop();
        }
    }
}

impl Shared {
    pub fn read(&self) -> RwLockReadGuard<'_, ()> {
        self.gate.read().unwrap_or_else(|p| p.into_inner())
    }

    pub fn write(&self) -> FsResult<RwLockWriteGuard<'_, ()>> {
        if self.session.is_none() {
            return Err(FsError::ReadOnly("volume is mounted read-only".into()));
        }
        let writer = self.gate.write().unwrap_or_else(|p| p.into_inner());
        self.readahead.invalidate();
        Ok(writer)
    }

    pub fn change<T>(&self, mut operation: impl FnMut(&Volume) -> ntfs::Result<T>) -> FsResult<T> {
        crate::flush::throttle(&self.volume);
        let _writer = self.write()?;
        match self.volume.transaction(&mut operation) {
            Err(e) if self.volume.sync_would_free_space(&e) => {
                self.volume.sync()?;
                Ok(self.volume.transaction(&mut operation)?)
            }
            outcome => Ok(outcome?),
        }
    }
}
