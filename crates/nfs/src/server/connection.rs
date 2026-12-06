use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use super::answer;
use crate::nfs3::Context;
use crate::replay::Replies;
use crate::rpc;
use crate::sequencer::Sequencer;

const SPARE_WORKERS: usize = 4;

pub(super) struct Connection {
    pub reader: Mutex<TcpStream>,
    pub writer: Mutex<TcpStream>,
    pub context: Arc<Context>,
    pub replies: Arc<Replies>,
    pub sequencer: Arc<Sequencer>,
    pub in_flight: Arc<AtomicUsize>,
    pub connected: Arc<AtomicUsize>,
    pub waiting: AtomicUsize,
    pub closed: AtomicBool,
}

impl Connection {
    pub fn add_worker(self: Arc<Self>) {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        thread::spawn(move || self.work());
    }

    fn work(self: Arc<Self>) {
        loop {
            let received = {
                let mut reader = self.reader.lock().unwrap_or_else(|p| p.into_inner());
                match rpc::read_record(&mut *reader) {
                    Ok(Some(record)) if !self.closed.load(Ordering::SeqCst) => {
                        self.in_flight.fetch_add(1, Ordering::SeqCst);
                        let ticket = self.sequencer.ticket(&record);
                        Some((record, ticket))
                    }
                    _ => None,
                }
            };
            let Some((record, ticket)) = received else {
                self.close();
                return;
            };
            if self.waiting.fetch_sub(1, Ordering::SeqCst) == 1 {
                self.clone().add_worker();
            }
            if let Some(ticket) = &ticket {
                self.sequencer.wait_for_turn(ticket);
            }
            let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| answer(&self.context, &self.replies, &record))).unwrap_or(None);
            if let Some(ticket) = ticket {
                self.sequencer.finish(ticket);
            }
            if let Some(reply) = answered {
                let mut writer = self.writer.lock().unwrap_or_else(|p| p.into_inner());
                let _ = rpc::write_record(&mut *writer, &reply).and_then(|_| writer.flush());
            }
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            if self.waiting.load(Ordering::SeqCst) >= SPARE_WORKERS {
                return;
            }
            self.waiting.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::SeqCst) {
            self.connected.fetch_sub(1, Ordering::SeqCst);
            let _ = self.reader.lock().unwrap_or_else(|p| p.into_inner()).shutdown(std::net::Shutdown::Read);
        }
    }
}
