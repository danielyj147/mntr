use std::time::{Duration, Instant};

use ntfs::prefetch::spans;

use crate::errors::FsResult;
use crate::mount::Filesystem;

const RECORDS_PER_STEP: usize = 256;
const MERGE_GAP: u64 = 256 * 1024;
const STREAM_MERGE_GAP: u64 = 64 * 1024;
const LONGEST_SPAN: u64 = 2 << 20;
const BACK_OFF: Duration = Duration::from_millis(20);

pub const WARM_BUDGET: u64 = ntfs::cache::DEFAULT_CACHE_BYTES as u64 * 3 / 4;

#[derive(Debug, Default, Clone)]
pub struct Warmed {
    pub records: usize,
    pub folders: usize,
    pub streams: usize,
    pub record_bytes: u64,
    pub swept_bytes: u64,
    pub seconds: f64,
    pub complete: bool,
    pub interrupted: bool,
}

pub struct Pacing<'a> {
    pub budget: u64,
    pub busy: &'a dyn Fn() -> bool,
    pub stop: &'a dyn Fn() -> bool,
}

impl Pacing<'_> {
    fn may_continue(&self, spent: u64) -> bool {
        while (self.busy)() {
            if (self.stop)() {
                return false;
            }
            std::thread::sleep(BACK_OFF);
        }
        !(self.stop)() && spent < self.budget
    }
}

struct Collected {
    extents: Vec<(u64, u64)>,
    bytes: u64,
    cap: u64,
}

impl Collected {
    fn within(cap: u64) -> Self {
        Collected { extents: Vec::new(), bytes: 0, cap }
    }

    fn take(&mut self, extents: Vec<(u64, u64)>) -> bool {
        let mut took = false;
        for (offset, length) in extents {
            let length = length.min(self.cap - self.bytes);
            if length == 0 {
                break;
            }
            self.bytes += length;
            self.extents.push((offset, length));
            took = true;
        }
        took
    }
}

impl Filesystem {
    pub fn warm_metadata(&self, pacing: &Pacing) -> FsResult<Warmed> {
        let started = Instant::now();
        let stopped = |warmed: Warmed| Ok(Warmed { seconds: started.elapsed().as_secs_f64(), interrupted: (pacing.stop)(), ..warmed });
        let mut warmed = Warmed::default();
        let mut in_use = {
            let _reader = self.shared.read();
            self.shared.volume.records_in_use()?
        };
        let record_budget = pacing.budget / 2;
        let sweep_budget = pacing.budget - record_budget;
        let (mut index, mut streams) = (Collected::within(sweep_budget), Collected::within(sweep_budget));
        loop {
            let step: Vec<u64> = in_use.by_ref().take(RECORDS_PER_STEP).collect();
            if step.is_empty() {
                break;
            }
            if !pacing.may_continue(0) {
                return stopped(warmed);
            }
            let _reader = self.shared.read();
            let volume = &self.shared.volume;
            let record_spans = spans(volume.record_extents_of(&step)?, MERGE_GAP, LONGEST_SPAN);
            let bytes: u64 = record_spans.iter().map(|(start, stop)| stop - start).sum();
            if warmed.record_bytes + bytes > record_budget {
                break;
            }
            for (start, stop) in record_spans {
                volume.prefetch_span(start, stop)?;
            }
            warmed.record_bytes += bytes;
            for &number in &step {
                warmed.folders += usize::from(index.take(volume.index_extents_if_directory(number).unwrap_or_default()));
                warmed.streams += usize::from(streams.take(volume.small_stream_extents(number).unwrap_or_default()));
            }
            warmed.records += step.len();
        }
        let sweeps = spans(index.extents, MERGE_GAP, LONGEST_SPAN).into_iter().chain(spans(streams.extents, STREAM_MERGE_GAP, LONGEST_SPAN));
        for (start, stop) in sweeps {
            if !pacing.may_continue(warmed.record_bytes + warmed.swept_bytes) {
                return stopped(warmed);
            }
            let _reader = self.shared.read();
            self.shared.volume.prefetch_span(start, stop)?;
            warmed.swept_bytes += stop - start;
        }
        let complete = in_use.next().is_none();
        Ok(Warmed { seconds: started.elapsed().as_secs_f64(), complete, ..warmed })
    }
}
