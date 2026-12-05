use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use ntfs::Volume;
use ntfs::cache::{CachedDevice, DEFAULT_CACHE_BYTES};
use ntfs::disk::BlockDevice;
use ntfs::session::Session;

use crate::errors::{FsError, FsResult};
use crate::flush::Flusher;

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
}

pub struct Filesystem {
    pub(crate) shared: Arc<Shared>,
    flusher: Option<Flusher>,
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
        let shared = Arc::new(Shared { volume, gate: RwLock::new(()), session });
        let flusher = shared.session.is_some().then(|| Flusher::start(shared.clone()));
        Ok((Self { shared, flusher }, report))
    }

    pub fn serial(&self) -> u64 {
        self.shared.volume.boot.serial
    }

    pub fn is_writable(&self) -> bool {
        self.shared.session.is_some()
    }

    pub fn sync(&self) -> FsResult<()> {
        let _writer = self.shared.write()?;
        self.shared.volume.sync()?;
        Ok(())
    }

    pub fn unmount(mut self) -> FsResult<()> {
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
        Ok(self.gate.write().unwrap_or_else(|p| p.into_inner()))
    }

    pub fn change<T>(&self, mut operation: impl FnMut(&Volume) -> ntfs::Result<T>) -> FsResult<T> {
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
