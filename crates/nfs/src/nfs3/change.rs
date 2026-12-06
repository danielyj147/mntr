use mntr_fs::{Attributes, FsError, FsResult, ItemId, Kind, NewTimes, Timestamp};

use super::{OK, Request, status_of};
use crate::attributes;
use crate::xdr::{Decoder, Truncated};

const UNSTABLE: u32 = 0;
const FILE_SYNC: u32 = 2;
const GUARDED: u32 = 1;
const EXCLUSIVE: u32 = 2;
const SET_TO_SERVER_TIME: u32 = 1;
const SET_TO_CLIENT_TIME: u32 = 2;
const EXIST: u32 = 17;
const NOTDIR: u32 = 20;
const NOT_SYNC: u32 = 10002;

#[derive(Default)]
pub struct NewAttributes {
    size: Option<u64>,
    accessed: Option<Timestamp>,
    modified: Option<Timestamp>,
}

impl NewAttributes {
    pub fn size(&self) -> Option<u64> {
        self.size
    }
}

fn time(arguments: &mut Decoder) -> Result<Option<Timestamp>, Truncated> {
    Ok(match arguments.u32()? {
        SET_TO_SERVER_TIME => Some(now()),
        SET_TO_CLIENT_TIME => {
            let (seconds, nanos) = (arguments.u32()? as i128, arguments.u32()? as i128);
            Some(Timestamp::from_unix_nanos(seconds * 1_000_000_000 + nanos))
        }
        _ => None,
    })
}

fn now() -> Timestamp {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    Timestamp::from_unix_nanos(since.as_nanos() as i128)
}

pub fn sattr3(arguments: &mut Decoder) -> Result<NewAttributes, Truncated> {
    for _ in 0..3 {
        if arguments.bool()? {
            arguments.u32()?;
        }
    }
    let size = match arguments.bool()? {
        true => Some(arguments.u64()?),
        false => None,
    };
    Ok(NewAttributes { size, accessed: time(arguments)?, modified: time(arguments)? })
}

fn apply(request: &Request, id: ItemId, wanted: &NewAttributes) -> FsResult<()> {
    let fs = &request.context.fs;
    if let Some(size) = wanted.size {
        fs.truncate(id, size)?;
    }
    if wanted.accessed.is_some() || wanted.modified.is_some() {
        fs.set_times(id, NewTimes { accessed: wanted.accessed, modified: wanted.modified, ..NewTimes::default() })?;
    }
    Ok(())
}

impl Request<'_> {
    fn wcc(&mut self, before: Option<&Attributes>, id: ItemId) {
        attributes::pre_op(&mut self.out, before);
        self.post_op(id);
    }

    fn empty_wcc(&mut self) {
        self.out.bool(false).bool(false);
    }

    fn before(&self, id: ItemId) -> Option<Attributes> {
        self.context.fs.attributes(id).ok()
    }
}

pub fn setattr(request: &mut Request) -> Result<(), Truncated> {
    let id = request.item()?;
    let wanted = sattr3(&mut request.arguments)?;
    let guard = match request.arguments.bool()? {
        true => Some((request.arguments.u32()?, request.arguments.u32()?)),
        false => None,
    };
    let id = match id {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.empty_wcc();
            return Ok(());
        }
    };
    let before = request.before(id);
    if let (Some((seconds, nanos)), Some(current)) = (guard, before.as_ref()) {
        let mut stamp = crate::xdr::Encoder::default();
        attributes::time(&mut stamp, current.changed);
        if stamp.bytes != [seconds.to_be_bytes(), nanos.to_be_bytes()].concat() {
            request.status(NOT_SYNC);
            request.wcc(before.as_ref(), id);
            return Ok(());
        }
    }
    let outcome = apply(request, id, &wanted);
    request.status(outcome.as_ref().map_or_else(status_of, |_| OK));
    request.wcc(before.as_ref(), id);
    Ok(())
}

pub fn write(request: &mut Request) -> Result<(), Truncated> {
    let id = request.item()?;
    let offset = request.arguments.u64()?;
    request.arguments.u32()?;
    let stable = request.arguments.u32()?;
    let data = request.arguments.opaque(super::read::LARGEST_TRANSFER as usize)?;
    let id = match id {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.empty_wcc();
            return Ok(());
        }
    };
    let before = request.before(id);
    crate::trace::write(id.0, offset, data.len(), before.as_ref().map_or(0, |a| a.size), stable);
    let fs = request.context.fs.clone();
    let outcome = fs.healthy().and_then(|_| fs.write(id, offset, data)).and_then(|_| if stable == UNSTABLE { Ok(()) } else { fs.sync() });
    match outcome {
        Ok(()) => {
            request.status(OK);
            request.wcc(before.as_ref(), id);
            let committed = if stable == UNSTABLE { UNSTABLE } else { FILE_SYNC };
            request.out.u32(data.len() as u32).u32(committed).fixed(&request.context.write_verifier);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.wcc(before.as_ref(), id);
        }
    }
    Ok(())
}

pub fn commit(request: &mut Request) -> Result<(), Truncated> {
    let id = request.item()?;
    let offset = request.arguments.u64()?;
    let count = request.arguments.u32()?;
    if let Ok(id) = &id {
        crate::trace::commit(id.0, offset, count);
    }
    let id = match id {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.empty_wcc();
            return Ok(());
        }
    };
    let before = request.before(id);
    match request.context.fs.commit() {
        Ok(()) => {
            request.status(OK);
            request.wcc(before.as_ref(), id);
            request.out.fixed(&request.context.write_verifier);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.wcc(before.as_ref(), id);
        }
    }
    Ok(())
}

fn created(request: &mut Request, directory: ItemId, before: Option<&Attributes>, outcome: FsResult<Attributes>) {
    match outcome {
        Ok(attributes) => {
            request.status(OK);
            request.out.bool(true);
            request.handle(attributes.id);
            let current = request.context.fs.attributes(attributes.id).ok();
            request.post_op_known(current.as_ref());
            request.wcc(before, directory);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.wcc(before, directory);
        }
    }
}

pub fn create(request: &mut Request) -> Result<(), Truncated> {
    let directory = request.item()?;
    let name = request.arguments.string(255)?;
    let how = request.arguments.u32()?;
    let (wanted, verifier) = match how {
        EXCLUSIVE => (NewAttributes::default(), Some(u64::from_be_bytes(request.arguments.fixed(8)?.try_into().unwrap()))),
        _ => (sattr3(&mut request.arguments)?, None),
    };
    let directory = match directory {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.empty_wcc();
            return Ok(());
        }
    };
    match super::sidecar::route(request, directory, &name) {
        Ok(super::sidecar::Route::Sidecar(sibling)) => {
            super::sidecar::create(request, directory, sibling, how, wanted.size);
            return Ok(());
        }
        Ok(_) => {}
        Err(e) => {
            request.status(status_of(&e));
            request.empty_wcc();
            return Ok(());
        }
    }
    let before = request.before(directory);
    let fs = request.context.fs.clone();
    let outcome = match fs.lookup(directory, &name) {
        Ok(existing) => match (how, verifier) {
            (EXCLUSIVE, Some(verifier)) if request.context.exclusive.matches(existing.id, verifier) => Ok(existing),
            (GUARDED | EXCLUSIVE, _) => {
                request.status(EXIST);
                request.wcc(before.as_ref(), directory);
                return Ok(());
            }
            _ if existing.kind == Kind::Directory => Err(FsError::IsADirectory),
            _ => apply(request, existing.id, &wanted).and_then(|_| fs.attributes(existing.id)),
        },
        Err(FsError::NotFound) => fs.create(directory, &name, Kind::File).and_then(|made| {
            if let Some(verifier) = verifier {
                request.context.exclusive.remember(made.id, verifier);
            }
            apply(request, made.id, &wanted).map(|_| made)
        }),
        Err(e) => Err(e),
    };
    created(request, directory, before.as_ref(), outcome);
    Ok(())
}

pub fn mkdir(request: &mut Request) -> Result<(), Truncated> {
    let directory = request.item()?;
    let name = request.arguments.string(255)?;
    let wanted = sattr3(&mut request.arguments)?;
    let directory = match directory {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.empty_wcc();
            return Ok(());
        }
    };
    let before = request.before(directory);
    let outcome = request.context.fs.create(directory, &name, Kind::Directory).and_then(|made| apply(request, made.id, &NewAttributes { size: None, ..wanted }).map(|_| made));
    created(request, directory, before.as_ref(), outcome);
    Ok(())
}

pub fn remove(request: &mut Request, directory_wanted: bool) -> Result<(), Truncated> {
    let directory = request.item()?;
    let name = request.arguments.string(255)?;
    let directory = match directory {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.empty_wcc();
            return Ok(());
        }
    };
    if !directory_wanted {
        match super::sidecar::route(request, directory, &name) {
            Ok(super::sidecar::Route::Sidecar(sibling)) => {
                super::sidecar::remove(request, directory, sibling);
                return Ok(());
            }
            Ok(super::sidecar::Route::MissingSibling) => {
                request.status(super::NOENT);
                request.wcc(None, directory);
                return Ok(());
            }
            _ => {}
        }
    }
    let before = request.before(directory);
    let fs = request.context.fs.clone();
    let outcome = fs.lookup(directory, &name).and_then(|target| match (target.kind, directory_wanted) {
        (Kind::Directory, false) => Err(FsError::IsADirectory),
        (Kind::File, true) => Err(FsError::NotADirectory),
        _ => fs.remove(directory, &name),
    });
    let status = match &outcome {
        Ok(()) => OK,
        Err(FsError::NotADirectory) => NOTDIR,
        Err(e) => status_of(e),
    };
    request.status(status);
    request.wcc(before.as_ref(), directory);
    Ok(())
}

pub fn rename(request: &mut Request) -> Result<(), Truncated> {
    let from_directory = request.item()?;
    let from = request.arguments.string(255)?;
    let to_directory = request.item()?;
    let to = request.arguments.string(255)?;
    let (from_directory, to_directory) = match (from_directory, to_directory) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(status), _) | (_, Err(status)) => {
            request.status(status);
            request.empty_wcc();
            request.empty_wcc();
            return Ok(());
        }
    };
    let from_route = super::sidecar::route(request, from_directory, &from);
    if let Ok(route @ (super::sidecar::Route::Sidecar(_) | super::sidecar::Route::MissingSibling)) = from_route {
        let to_route = super::sidecar::route(request, to_directory, &to).unwrap_or(super::sidecar::Route::Real);
        super::sidecar::rename(request, (from_directory, route), (to_directory, to_route));
        return Ok(());
    }
    let (from_before, to_before) = (request.before(from_directory), request.before(to_directory));
    let outcome = request.context.fs.rename(from_directory, &from, to_directory, &to, true);
    request.status(outcome.as_ref().map_or_else(status_of, |_| OK));
    request.wcc(from_before.as_ref(), from_directory);
    request.wcc(to_before.as_ref(), to_directory);
    Ok(())
}
