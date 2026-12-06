use std::io;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::nfs3::{self, Context};

mod connection;

use crate::replay::{Replies, Seen};
use crate::rpc::{self, Outcome, Parsed};
use crate::sequencer::Sequencer;
use crate::{mountd, trace};
use connection::Connection;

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
        self.connected.fetch_add(1, Ordering::SeqCst);
        let connection = Connection {
            writer: Mutex::new(stream.try_clone()?),
            reader: Mutex::new(stream),
            context: self.context.clone(),
            replies: self.replies.clone(),
            sequencer: self.sequencer.clone(),
            in_flight: self.in_flight.clone(),
            connected: self.connected.clone(),
            waiting: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
        };
        Arc::new(connection).add_worker();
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
            let micros = started.elapsed().as_micros();
            let reply = rpc::reply(xid, outcome);
            trace::finished(xid, procedure, micros, &reply);
            if remembered {
                replies.finish(xid, procedure, &reply);
            }
            Some(reply)
        }
    }
}
