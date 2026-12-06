use std::collections::HashMap;
use std::sync::{Condvar, Mutex, MutexGuard};

use crate::nfs3;
use crate::rpc::{self, Parsed};

const SETATTR: u32 = 2;
const READ: u32 = 6;
const WRITE: u32 = 7;
const COMMIT: u32 = 21;

#[derive(Default)]
struct Queue {
    issued: u64,
    finished: u64,
}

#[derive(Default)]
pub struct Sequencer {
    queues: Mutex<HashMap<Vec<u8>, Queue>>,
    turn: Condvar,
}

pub struct Ticket {
    handle: Vec<u8>,
    number: u64,
}

fn ordered_handle(record: &[u8]) -> Option<Vec<u8>> {
    let Ok(Parsed::Call(mut call)) = rpc::parse_call(record) else { return None };
    let ordered = call.program == nfs3::PROGRAM && call.version == nfs3::VERSION && matches!(call.procedure, SETATTR | READ | WRITE | COMMIT);
    ordered.then(|| call.arguments.opaque(64).ok().map(<[u8]>::to_vec)).flatten()
}

impl Sequencer {
    fn queues(&self) -> MutexGuard<'_, HashMap<Vec<u8>, Queue>> {
        self.queues.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn ticket(&self, record: &[u8]) -> Option<Ticket> {
        let handle = ordered_handle(record)?;
        let mut queues = self.queues();
        let queue = queues.entry(handle.clone()).or_default();
        let number = queue.issued;
        queue.issued += 1;
        Some(Ticket { handle, number })
    }

    pub fn wait_for_turn(&self, ticket: &Ticket) {
        let mut queues = self.queues();
        while queues.get(&ticket.handle).is_some_and(|q| q.finished < ticket.number) {
            queues = self.turn.wait(queues).unwrap_or_else(|p| p.into_inner());
        }
    }

    pub fn finish(&self, ticket: Ticket) {
        let mut queues = self.queues();
        if let Some(queue) = queues.get_mut(&ticket.handle) {
            queue.finished = queue.finished.max(ticket.number + 1);
            if queue.finished == queue.issued {
                queues.remove(&ticket.handle);
            }
        }
        drop(queues);
        self.turn.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xdr::Encoder;
    use std::sync::Arc;

    fn write_call(handle: &[u8], offset: u64) -> Vec<u8> {
        let mut out = Encoder::default();
        out.u32(1).u32(0).u32(2).u32(nfs3::PROGRAM).u32(nfs3::VERSION).u32(WRITE).u32(0).u32(0).u32(0).u32(0);
        out.opaque(handle).u64(offset);
        out.bytes
    }

    #[test]
    fn runs_writes_to_one_file_in_arrival_order() {
        let sequencer = Arc::new(Sequencer::default());
        let applied = Arc::new(Mutex::new(Vec::new()));
        let tickets: Vec<Ticket> = (0..32).map(|i| sequencer.ticket(&write_call(b"same-file", i)).unwrap()).collect();
        let workers: Vec<_> = tickets
            .into_iter()
            .enumerate()
            .rev()
            .map(|(i, ticket)| {
                let (sequencer, applied) = (sequencer.clone(), applied.clone());
                std::thread::spawn(move || {
                    sequencer.wait_for_turn(&ticket);
                    applied.lock().unwrap().push(i);
                    sequencer.finish(ticket);
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        assert_eq!(*applied.lock().unwrap(), (0..32).collect::<Vec<_>>());
        assert!(sequencer.queues().is_empty());
    }

    #[test]
    fn orders_reads_with_writes_of_the_same_file_but_leaves_other_calls_and_files_alone() {
        let sequencer = Sequencer::default();
        let call = |procedure: u32, handle: &[u8]| {
            let mut record = write_call(handle, 0);
            record[20..24].copy_from_slice(&procedure.to_be_bytes());
            record
        };
        assert_eq!(sequencer.ticket(&call(WRITE, b"file")).unwrap().number, 0);
        assert_eq!(sequencer.ticket(&call(READ, b"file")).unwrap().number, 1);
        assert!(sequencer.ticket(&call(1, b"file")).is_none());
        assert_eq!(sequencer.ticket(&call(READ, b"other")).unwrap().number, 0);
    }
}
