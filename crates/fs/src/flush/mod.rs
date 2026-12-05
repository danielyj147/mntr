use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::mount::Shared;

const TICK: Duration = Duration::from_millis(250);
const MAX_AGE_SECONDS: f64 = 1.0;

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
                if shared.volume.disk.batch_state().age_seconds >= MAX_AGE_SECONDS
                    && let Ok(_writer) = shared.write()
                {
                    let _ = shared.volume.sync();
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
