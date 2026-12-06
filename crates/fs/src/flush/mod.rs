use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use ntfs::transaction::BatchLimits;

use crate::errors::{FsError, FsResult};
use crate::mount::Shared;

const TICK: Duration = Duration::from_millis(50);
const UNCOMMITTED_WINDOW: Duration = Duration::from_secs(1);
const SOFT_LEVELS: usize = 48;
const SOFT_BYTES: u64 = 64 << 20;
const THROTTLE_LEVELS: usize = 128;
pub(crate) const HARD_LIMITS: BatchLimits = BatchLimits { levels: 1024, bytes: 256 << 20, age_seconds: 15.0 };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    OnCommit,
    Within(Duration),
}

impl Durability {
    pub fn from_environment() -> Self {
        match std::env::var("MNTR_FLUSH_WITHIN_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            Some(millis) => Durability::Within(Duration::from_millis(millis)),
            None => Durability::OnCommit,
        }
    }

    fn window(self) -> Duration {
        match self {
            Durability::OnCommit => UNCOMMITTED_WINDOW,
            Durability::Within(window) => window,
        }
    }
}

pub(crate) fn throttle(volume: &ntfs::Volume) {
    let batch = volume.disk.batch_state();
    if batch.levels >= THROTTLE_LEVELS || batch.bytes >= SOFT_BYTES {
        volume.wait_for_running_flush();
    }
}

pub(crate) struct Flushing {
    pub durability: Mutex<Durability>,
    failure: Mutex<Option<String>>,
}

impl Default for Flushing {
    fn default() -> Self {
        Self { durability: Mutex::new(Durability::OnCommit), failure: Mutex::new(None) }
    }
}

impl Flushing {
    pub fn durability(&self) -> Durability {
        *self.durability.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn failure(&self) -> Option<String> {
        self.failure.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn healthy(&self) -> FsResult<()> {
        match self.failure() {
            Some(problem) => Err(FsError::Io(format!("an earlier background write to the disk failed: {problem}"))),
            None => Ok(()),
        }
    }

    pub fn record(&self, outcome: &ntfs::Result<usize>) {
        *self.failure.lock().unwrap_or_else(|p| p.into_inner()) = outcome.as_ref().err().map(|e| e.to_string());
    }
}

pub(crate) struct Flusher {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Flusher {
    pub fn start(shared: Arc<Shared>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                thread::sleep(TICK);
                let window = shared.flushing.durability().window().as_secs_f64();
                let batch = shared.volume.disk.batch_state();
                if batch.age_seconds >= window || batch.levels >= SOFT_LEVELS || batch.bytes >= SOFT_BYTES {
                    shared.flushing.record(&shared.volume.sync());
                }
            }
        });
        Self { stop, thread }
    }

    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.join();
    }
}
