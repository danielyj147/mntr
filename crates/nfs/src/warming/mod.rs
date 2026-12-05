use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};

use mntr_fs::{FsResult, Pacing, WARM_BUDGET, Warmed};

use crate::server::Server;

pub fn start(server: &Server, report: impl FnOnce(FsResult<Warmed>) + Send + 'static) -> JoinHandle<()> {
    let (fs, in_flight, stop) = (server.context().fs.clone(), server.in_flight(), server.stopper());
    thread::spawn(move || {
        let busy = || in_flight.load(Ordering::SeqCst) > 0;
        let stopping = || stop.load(Ordering::SeqCst);
        report(fs.warm_metadata(&Pacing { budget: WARM_BUDGET, busy: &busy, stop: &stopping }));
    })
}

pub fn describe(outcome: &FsResult<Warmed>) -> String {
    match outcome {
        Ok(w) => format!(
            "warmed metadata: {} records, {} folders, {} files' small streams, {:.1} MiB in {:.1} s{}",
            w.records,
            w.folders,
            w.streams,
            (w.record_bytes + w.swept_bytes) as f64 / 1048576.0,
            w.seconds,
            match (w.complete, w.interrupted) {
                (_, true) => " (stopped early)",
                (false, false) => " (cache budget reached; the rest is read on demand)",
                (true, false) => "",
            }
        ),
        Err(e) => format!("warming metadata failed: {e}"),
    }
}
