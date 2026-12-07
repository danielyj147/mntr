use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::errors::FsResult;
use crate::items::{ItemId, inode};
use crate::mount::Shared;

const START_AFTER_BYTES: u64 = 2 << 20;
const CHUNK_BYTES: usize = 1 << 20;
const CHUNKS_AHEAD: usize = 2;
const STREAMS: usize = 4;
const FETCH_WAIT: Duration = Duration::from_secs(2);
const DISCARDS_BEFORE_PAUSING: u32 = 2;
const PAUSE_BYTES: u64 = 64 << 20;

pub type PrefetchObserver = Box<dyn Fn(ItemId, u64, usize) + Send + Sync>;

struct Chunk {
    offset: u64,
    data: Vec<u8>,
    generation: u64,
}

impl Chunk {
    fn end(&self) -> u64 {
        self.offset + self.data.len() as u64
    }

    fn reaches_end_of_file(&self) -> bool {
        self.data.len() < CHUNK_BYTES
    }
}

struct Stream {
    id: ItemId,
    next: u64,
    sequential: u64,
    ahead: VecDeque<Chunk>,
    fetching: Option<u64>,
    discarded: u32,
    paused_until: u64,
    used: Instant,
}

impl Stream {
    fn new(id: ItemId, offset: u64, got: usize) -> Self {
        Self { id, next: offset + got as u64, sequential: got as u64, ahead: VecDeque::new(), fetching: None, discarded: 0, paused_until: 0, used: Instant::now() }
    }

    fn fetch_from(&self) -> u64 {
        self.ahead.back().map_or(self.next, Chunk::end).max(self.next)
    }

    fn discard(&mut self, at: u64) {
        self.ahead.clear();
        self.discarded += 1;
        if self.discarded >= DISCARDS_BEFORE_PAUSING {
            self.discarded = 0;
            self.paused_until = at + PAUSE_BYTES;
        }
    }

    fn wants_more(&self) -> bool {
        self.next >= self.paused_until
            && self.fetching.is_none()
            && self.sequential >= START_AFTER_BYTES
            && !self.ahead.back().is_some_and(Chunk::reaches_end_of_file)
            && self.fetch_from() - self.next < (CHUNKS_AHEAD * CHUNK_BYTES) as u64
    }

    fn being_fetched(&self, offset: u64) -> bool {
        self.fetching.is_some_and(|at| at <= offset && offset < at + CHUNK_BYTES as u64)
    }
}

#[derive(Default)]
pub(crate) struct Readahead {
    streams: Mutex<Vec<Stream>>,
    changed: Condvar,
    generation: AtomicU64,
    stop: AtomicBool,
    hits: AtomicU64,
    observer: Mutex<Option<PrefetchObserver>>,
}

impl Readahead {
    fn streams(&self) -> MutexGuard<'_, Vec<Stream>> {
        self.streams.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    pub fn observe(&self, observer: PrefetchObserver) {
        *self.observer.lock().unwrap_or_else(|p| p.into_inner()) = Some(observer);
    }

    pub fn read(&self, id: ItemId, offset: u64, buf: &mut [u8], read_now: impl FnOnce(&mut [u8]) -> FsResult<usize>) -> FsResult<usize> {
        if let Some(got) = self.serve(id, offset, buf) {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(got);
        }
        let got = read_now(buf)?;
        self.note(id, offset, got);
        Ok(got)
    }

    fn serve(&self, id: ItemId, offset: u64, buf: &mut [u8]) -> Option<usize> {
        let mut streams = self.streams();
        let deadline = Instant::now() + FETCH_WAIT;
        while streams.iter().any(|s| s.id == id && s.being_fetched(offset)) && Instant::now() < deadline {
            streams = self.changed.wait_timeout(streams, FETCH_WAIT).unwrap_or_else(|p| p.into_inner()).0;
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let stream = streams.iter_mut().find(|s| s.id == id)?;
        if stream.ahead.iter().any(|c| c.generation != generation) {
            stream.discard(offset);
            return None;
        }
        while stream.ahead.front().is_some_and(|c| c.end() <= offset && !c.reaches_end_of_file()) {
            stream.ahead.pop_front();
        }
        let chunk = stream.ahead.iter().find(|c| c.offset <= offset && offset < c.end().max(c.offset + 1))?;
        let wanted_end = offset + buf.len() as u64;
        if wanted_end > chunk.end() && !chunk.reaches_end_of_file() {
            return None;
        }
        let from = (offset - chunk.offset) as usize;
        let got = (chunk.data.len().saturating_sub(from)).min(buf.len());
        buf[..got].copy_from_slice(&chunk.data[from..from + got]);
        stream.sequential += got as u64;
        stream.next = offset + got as u64;
        stream.used = Instant::now();
        drop(streams);
        self.changed.notify_all();
        Some(got)
    }

    fn note(&self, id: ItemId, offset: u64, got: usize) {
        let mut streams = self.streams();
        match streams.iter_mut().find(|s| s.id == id) {
            Some(stream) if stream.next == offset => {
                stream.sequential += got as u64;
                stream.next = offset + got as u64;
                stream.used = Instant::now();
            }
            Some(stream) => {
                let fresh = Stream::new(id, offset, got);
                *stream = match offset {
                    0 => fresh,
                    _ => Stream { discarded: stream.discarded, paused_until: stream.paused_until, ..fresh },
                };
            }
            None => {
                if streams.len() >= STREAMS
                    && let Some(oldest) = streams.iter().enumerate().filter(|(_, s)| s.fetching.is_none()).min_by_key(|(_, s)| s.used).map(|(i, _)| i)
                {
                    streams.remove(oldest);
                }
                if streams.len() < STREAMS {
                    streams.push(Stream::new(id, offset, got));
                }
            }
        }
        drop(streams);
        self.changed.notify_all();
    }

    fn next_fetch(&self) -> Option<(ItemId, u64)> {
        let mut streams = self.streams();
        loop {
            if self.stop.load(Ordering::SeqCst) {
                return None;
            }
            if let Some(stream) = streams.iter_mut().find(|s| s.wants_more()) {
                let at = stream.fetch_from();
                stream.fetching = Some(at);
                return Some((stream.id, at));
            }
            streams = self.changed.wait(streams).unwrap_or_else(|p| p.into_inner());
        }
    }

    fn fetched(&self, id: ItemId, at: u64, outcome: Option<(Vec<u8>, u64)>) {
        let mut streams = self.streams();
        if let Some(stream) = streams.iter_mut().find(|s| s.id == id && s.fetching == Some(at)) {
            stream.fetching = None;
            match outcome {
                Some((data, generation)) if at == stream.fetch_from() => stream.ahead.push_back(Chunk { offset: at, data, generation }),
                Some(_) => {}
                None => stream.paused_until = u64::MAX,
            }
        }
        drop(streams);
        self.changed.notify_all();
    }

    fn shut(&self) {
        let _streams = self.streams();
        self.stop.store(true, Ordering::SeqCst);
        self.changed.notify_all();
    }
}

pub(crate) struct Prefetcher {
    shared: Arc<Shared>,
    thread: JoinHandle<()>,
}

impl Prefetcher {
    pub fn start(shared: Arc<Shared>) -> Self {
        let working = shared.clone();
        let thread = thread::spawn(move || {
            let readahead = &working.readahead;
            while let Some((id, at)) = readahead.next_fetch() {
                let mut data = vec![0u8; CHUNK_BYTES];
                let outcome = {
                    let _reader = working.read();
                    let generation = readahead.generation.load(Ordering::SeqCst);
                    let volume = &working.volume;
                    inode(volume, id).ok().and_then(|node| volume.read_data(&node, &[], at, &mut data).ok()).map(|got| (got, generation))
                };
                let outcome = outcome.map(|(got, generation)| {
                    data.truncate(got);
                    (data, generation)
                });
                if let (Some((data, _)), Some(observe)) = (outcome.as_ref().filter(|(data, _)| !data.is_empty()), readahead.observer.lock().unwrap_or_else(|p| p.into_inner()).as_ref()) {
                    observe(id, at, data.len());
                }
                readahead.fetched(id, at, outcome);
            }
        });
        Self { shared, thread }
    }

    pub fn stop(self) {
        self.shared.readahead.shut();
        let _ = self.thread.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_never_loses_the_wake_up() {
        for round in 0..100_000u32 {
            let readahead = Arc::new(Readahead::default());
            let poking = Arc::new(AtomicBool::new(true));
            let fetcher = {
                let readahead = readahead.clone();
                thread::spawn(move || readahead.next_fetch())
            };
            let poker = {
                let (readahead, poking) = (readahead.clone(), poking.clone());
                thread::spawn(move || {
                    while poking.load(Ordering::SeqCst) {
                        readahead.changed.notify_all();
                    }
                })
            };
            thread::sleep(Duration::from_micros(u64::from(round % 20)));
            poking.store(false, Ordering::SeqCst);
            poker.join().unwrap();
            readahead.shut();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !fetcher.is_finished() {
                assert!(Instant::now() < deadline, "round {round}: the prefetcher slept through the stop");
                thread::yield_now();
            }
            assert!(fetcher.join().unwrap().is_none());
        }
    }
}
