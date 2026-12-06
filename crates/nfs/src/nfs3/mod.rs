mod change;
mod directory;
mod info;
mod lookup;
mod read;
mod refuse;
mod sidecar;

use std::sync::Arc;

use mntr_fs::{Attributes, Filesystem, FsError, ItemId};

use crate::attributes;
use crate::cookies::Cookies;
use crate::exclusive::Exclusive;
use crate::handles::{self, Handles, Refused, Target};
use crate::rpc::{Credentials, Outcome};
use crate::sidecars::Sidecars;
use crate::xdr::{Decoder, Encoder, Truncated};

pub const PROGRAM: u32 = 100003;
pub const VERSION: u32 = 3;

pub const OK: u32 = 0;
pub const NOENT: u32 = 2;
pub const IO: u32 = 5;
pub const ISDIR: u32 = 21;
pub const INVAL: u32 = 22;
pub const ROFS: u32 = 30;
pub const NOTDIR: u32 = 20;
pub const STALE: u32 = 70;
pub const BADHANDLE: u32 = 10001;
pub const NOTSUPP: u32 = 10004;

pub struct Context {
    pub fs: Arc<Filesystem>,
    pub handles: Handles,
    pub fsid: u64,
    pub owner: Credentials,
    pub write_verifier: [u8; 8],
    pub cookies: Cookies,
    pub exclusive: Exclusive,
    pub sidecars: Sidecars,
    pub admission: Admission,
    pub released: Released,
}

type Hook = Box<dyn Fn() + Send + Sync>;

#[derive(Default)]
pub struct Released {
    hook: std::sync::Mutex<Option<Hook>>,
}

impl Released {
    pub fn notify_with(&self, hook: impl Fn() + Send + Sync + 'static) {
        *self.hook.lock().unwrap_or_else(|p| p.into_inner()) = Some(Box::new(hook));
    }

    pub fn fire(&self) {
        if let Some(hook) = self.hook.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
            hook();
        }
    }
}

#[derive(Default)]
pub struct Admission {
    export: std::sync::Mutex<Option<String>>,
}

impl Admission {
    pub fn open(&self, export: &str) {
        *self.export.lock().unwrap_or_else(|p| p.into_inner()) = Some(export.to_string());
    }

    pub fn close(&self) {
        *self.export.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    pub fn admits(&self, export: &str) -> bool {
        self.export.lock().unwrap_or_else(|p| p.into_inner()).as_deref() == Some(export)
    }
}

pub struct Secret(pub u64);

impl Secret {
    pub fn random() -> std::io::Result<Self> {
        use std::io::Read;
        let mut bytes = [0u8; 8];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(Self(u64::from_ne_bytes(bytes)))
    }
}

impl Context {
    pub fn new(fs: Filesystem, owner: Credentials, secret: Secret) -> Self {
        let serial = fs.serial();
        crate::trace::observe_flushes(&fs);
        let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
        Self {
            fs: Arc::new(fs),
            handles: Handles::new(serial, secret.0),
            fsid: serial,
            owner,
            write_verifier: (started ^ std::process::id() as u64).to_be_bytes(),
            cookies: Cookies::default(),
            exclusive: Exclusive::default(),
            sidecars: Sidecars::default(),
            admission: Admission::default(),
            released: Released::default(),
        }
    }
}

pub const NON_IDEMPOTENT: [u32; 8] = [8, 9, 10, 11, 12, 13, 14, 15];

pub struct Request<'a> {
    pub context: &'a Context,
    pub arguments: Decoder<'a>,
    pub out: Encoder,
}

impl Request<'_> {
    pub fn item(&mut self) -> Result<Result<ItemId, u32>, Truncated> {
        Ok(match self.target()? {
            Ok(Target::Item(id)) => Ok(id),
            Ok(Target::Sidecar(_)) => Err(NOTDIR),
            Err(status) => Err(status),
        })
    }

    pub fn target(&mut self) -> Result<Result<Target, u32>, Truncated> {
        let handle = self.arguments.opaque(64)?;
        Ok(self.context.handles.decode(handle).map_err(|refused| match refused {
            Refused::Malformed => BADHANDLE,
            Refused::OtherVolume => STALE,
        }))
    }

    pub fn handle(&mut self, id: ItemId) {
        let handle: [u8; handles::LENGTH] = self.context.handles.encode(id);
        self.out.opaque(&handle);
    }

    pub fn attributes(&mut self, attributes: &Attributes) {
        attributes::fattr3(&mut self.out, attributes, self.context.owner, self.context.fsid);
    }

    pub fn post_op(&mut self, id: ItemId) {
        let current = self.context.fs.attributes(id).ok();
        attributes::post_op(&mut self.out, current.as_ref(), self.context.owner, self.context.fsid);
    }

    pub fn post_op_known(&mut self, attributes: Option<&Attributes>) {
        attributes::post_op(&mut self.out, attributes, self.context.owner, self.context.fsid);
    }

    pub fn status(&mut self, status: u32) {
        self.out.u32(status);
    }
}

pub fn status_of(error: &FsError) -> u32 {
    match error {
        FsError::NotFound => NOENT,
        FsError::Exists => 17,
        FsError::NotADirectory => 20,
        FsError::IsADirectory => ISDIR,
        FsError::NotEmpty => 66,
        FsError::NoSpace(_) => 28,
        FsError::ReadOnly(_) => ROFS,
        FsError::TooLarge(_) => 27,
        FsError::Unsupported(_) | FsError::NoAttribute => NOTSUPP,
        FsError::InvalidName(_) => INVAL,
        FsError::Stale => STALE,
        FsError::Io(_) => IO,
    }
}

pub fn dispatch(context: &Context, procedure: u32, arguments: Decoder<'_>) -> Outcome {
    let mut request = Request { context, arguments, out: Encoder::default() };
    let first = request.arguments.clone().opaque(64).ok().and_then(|h| context.handles.decode(h).ok());
    let first = match first {
        Some(Target::Item(id)) => context.sidecars.alias_of(id).map(Target::Sidecar).or(first),
        other => other,
    };
    if let Some(Target::Sidecar(sibling)) = first {
        return match sidecar::dispatch(&mut request, procedure, sibling) {
            Ok(()) => Outcome::Success(request.out),
            Err(Truncated) => Outcome::GarbageArguments,
        };
    }
    let handled = match procedure {
        0 => Ok(()),
        1 => lookup::getattr(&mut request),
        3 => lookup::lookup(&mut request),
        4 => lookup::access(&mut request),
        6 => read::read(&mut request),
        16 => directory::readdir(&mut request, false),
        17 => directory::readdir(&mut request, true),
        18 => info::fsstat(&mut request),
        19 => info::fsinfo(&mut request),
        20 => info::pathconf(&mut request),
        5 | 10 | 11 | 15 => refuse::refuse(&mut request, procedure, NOTSUPP),
        2 | 7..=9 | 12..=14 | 21 if !context.fs.is_writable() => refuse::refuse(&mut request, procedure, ROFS),
        2 => change::setattr(&mut request),
        7 => change::write(&mut request),
        8 => change::create(&mut request),
        9 => change::mkdir(&mut request),
        12 => change::remove(&mut request, false),
        13 => change::remove(&mut request, true),
        14 => change::rename(&mut request),
        21 => change::commit(&mut request),
        _ => return Outcome::ProcedureUnavailable,
    };
    match handled {
        Ok(()) => Outcome::Success(request.out),
        Err(Truncated) => Outcome::GarbageArguments,
    }
}
