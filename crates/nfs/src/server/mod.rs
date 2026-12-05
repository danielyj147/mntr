use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::nfs3::{self, Context};
use crate::replay::{Replies, Seen};
use crate::rpc::{self, Outcome, Parsed};
use crate::sequencer::Sequencer;
use crate::{mountd, trace};

const ACCEPT_POLL: Duration = Duration::from_millis(100);

pub struct Server {
    context: Arc<Context>,
    replies: Arc<Replies>,
    sequencer: Arc<Sequencer>,
    stop: Arc<AtomicBool>,
    in_flight: Arc<AtomicUsize>,
    connected: Arc<AtomicUsize>,
    connections: Arc<Mutex<Vec<TcpStream>>>,
}

impl Server {
    pub fn new(context: Context) -> Self {
        Self {
            context: Arc::new(context),
            replies: Arc::new(Replies::default()),
            sequencer: Arc::new(Sequencer::default()),
            stop: Arc::new(AtomicBool::new(false)),
            in_flight: Arc::new(AtomicUsize::new(0)),
            connected: Arc::new(AtomicUsize::new(0)),
            connections: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn context(&self) -> &Context {
        &self.context
    }

    pub fn connected_clients(&self) -> usize {
        self.connected.load(Ordering::SeqCst)
    }

    pub fn in_flight(&self) -> Arc<AtomicUsize> {
        self.in_flight.clone()
    }

    pub fn stopper(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    pub fn serve(&self, listener: TcpListener) -> io::Result<()> {
        listener.set_nonblocking(true)?;
        while !self.stop.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => self.adopt(stream)?,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
                Err(e) => return Err(e),
            }
        }
        for stream in self.connections.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        while self.in_flight.load(Ordering::SeqCst) > 0 {
            thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    pub fn into_context(self) -> Option<Context> {
        for _ in 0..500 {
            if Arc::strong_count(&self.context) == 1 {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        Arc::try_unwrap(self.context).ok()
    }

    fn adopt(&self, stream: TcpStream) -> io::Result<()> {
        stream.set_nonblocking(false)?;
        stream.set_nodelay(true)?;
        self.connections.lock().unwrap_or_else(|p| p.into_inner()).push(stream.try_clone()?);
        let writer = Arc::new(Mutex::new(stream.try_clone()?));
        let (context, in_flight, replies) = (self.context.clone(), self.in_flight.clone(), self.replies.clone());
        let connected = self.connected.clone();
        let sequencer = self.sequencer.clone();
        connected.fetch_add(1, Ordering::SeqCst);
        thread::spawn(move || {
            let mut reader = stream;
            while let Ok(Some(record)) = rpc::read_record(&mut reader) {
                in_flight.fetch_add(1, Ordering::SeqCst);
                let ticket = sequencer.ticket(&record);
                let (context, writer, in_flight, replies, sequencer) = (context.clone(), writer.clone(), in_flight.clone(), replies.clone(), sequencer.clone());
                thread::spawn(move || {
                    if let Some(ticket) = &ticket {
                        sequencer.wait_for_turn(ticket);
                    }
                    let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| answer(&context, &replies, &record))).unwrap_or(None);
                    if let Some(ticket) = ticket {
                        sequencer.finish(ticket);
                    }
                    if let Some(reply) = answered {
                        let mut writer = writer.lock().unwrap_or_else(|p| p.into_inner());
                        let _ = rpc::write_record(&mut *writer, &reply).and_then(|_| writer.flush());
                    }
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                });
            }
            connected.fetch_sub(1, Ordering::SeqCst);
        });
        Ok(())
    }
}

fn answer(context: &Context, replies: &Replies, record: &[u8]) -> Option<Vec<u8>> {
    match rpc::parse_call(record).ok()? {
        Parsed::WrongRpcVersion { xid } => Some(rpc::rpc_version_mismatch(xid)),
        Parsed::Call(call) => {
            trace::call(call.xid, call.program, call.procedure, call.credentials.uid);
            let remembered = call.program == nfs3::PROGRAM && nfs3::NON_IDEMPOTENT.contains(&call.procedure);
            if remembered {
                match replies.begin(call.xid, call.procedure) {
                    Seen::New => {}
                    Seen::StillRunning => {
                        trace::duplicate(call.xid, false);
                        return None;
                    }
                    Seen::Answered(reply) => {
                        trace::duplicate(call.xid, true);
                        return Some(reply);
                    }
                }
            }
            let (xid, procedure) = (call.xid, call.procedure);
            let started = std::time::Instant::now();
            let outcome = match (call.program, call.version) {
                (nfs3::PROGRAM, nfs3::VERSION) => nfs3::dispatch(context, call.procedure, call.arguments),
                (nfs3::PROGRAM, _) => Outcome::ProgramMismatch { low: nfs3::VERSION, high: nfs3::VERSION },
                (mountd::PROGRAM, mountd::VERSION) => mountd::dispatch(context, call.procedure, call.arguments),
                (mountd::PROGRAM, _) => Outcome::ProgramMismatch { low: mountd::VERSION, high: mountd::VERSION },
                _ => Outcome::ProgramUnavailable,
            };
            trace::finished(xid, procedure, started.elapsed().as_micros());
            let reply = rpc::reply(xid, outcome);
            if remembered {
                replies.finish(xid, procedure, &reply);
            }
            Some(reply)
        }
    }
}
