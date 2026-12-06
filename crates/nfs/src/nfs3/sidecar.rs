use mntr_fs::{FsError, FsResult, ItemId};

use super::change::sattr3;
use super::read::LARGEST_TRANSFER;
use super::{NOTDIR, OK, Request, STALE, refuse, status_of};
use crate::attributes;
use crate::handles;
use crate::sidecars::sibling_of;
use crate::xdr::Truncated;

const UNSTABLE: u32 = 0;
const FILE_SYNC: u32 = 2;
const GUARDED: u32 = 1;
const EXCLUSIVE: u32 = 2;
const EXIST: u32 = 17;
const NOENT: u32 = 2;
const INVAL: u32 = 22;
const SIDECAR_TRACE: u64 = 1 << 62;

pub enum Route {
    Real,
    Sidecar(ItemId),
    MissingSibling,
}

pub fn route(request: &Request, directory: ItemId, name: &str) -> FsResult<Route> {
    let Some(sibling) = sibling_of(name) else { return Ok(Route::Real) };
    let fs = &request.context.fs;
    match fs.lookup(directory, name) {
        Ok(_) => Ok(Route::Real),
        Err(FsError::NotFound) => match fs.lookup(directory, sibling) {
            Ok(found) => Ok(Route::Sidecar(found.id)),
            Err(FsError::NotFound) => Ok(Route::MissingSibling),
            Err(e) => Err(e),
        },
        Err(e) => Err(e),
    }
}

impl Request<'_> {
    fn sidecar_attributes(&mut self, sibling: ItemId) -> bool {
        let fs = self.context.fs.clone();
        match (fs.attributes(sibling), self.context.sidecars.content(&fs, sibling)) {
            (Ok(attributes), Ok(Some(content))) => {
                attributes::sidecar_fattr3(&mut self.out, &attributes, content.len() as u64, self.context.owner, self.context.fsid);
                true
            }
            _ => false,
        }
    }

    fn sidecar_post_op(&mut self, sibling: ItemId) {
        let mut probe = crate::xdr::Encoder::default();
        std::mem::swap(&mut probe, &mut self.out);
        let present = self.sidecar_attributes(sibling);
        std::mem::swap(&mut probe, &mut self.out);
        self.out.bool(present);
        self.out.bytes.extend_from_slice(&probe.bytes);
    }

    fn sidecar_handle(&mut self, sibling: ItemId) {
        let handle: [u8; handles::LENGTH] = self.context.handles.encode_sidecar(sibling);
        self.out.opaque(&handle);
    }
}

pub fn dispatch(request: &mut Request, procedure: u32, sibling: ItemId) -> Result<(), Truncated> {
    request.arguments.opaque(64)?;
    let fs = request.context.fs.clone();
    let sidecars = &request.context.sidecars;
    match procedure {
        1 => {
            let mut body = crate::xdr::Encoder::default();
            std::mem::swap(&mut body, &mut request.out);
            let present = request.sidecar_attributes(sibling);
            std::mem::swap(&mut body, &mut request.out);
            request.status(if present { OK } else { STALE });
            request.out.bytes.extend_from_slice(&body.bytes);
        }
        2 => {
            let wanted = sattr3(&mut request.arguments)?;
            if request.arguments.bool()? {
                request.arguments.u64()?;
            }
            let outcome = match wanted.size() {
                Some(size) => sidecars.truncate(&fs, sibling, size),
                None => Ok(()),
            };
            request.status(outcome.as_ref().map_or_else(status_of, |_| OK));
            request.out.bool(false);
            request.sidecar_post_op(sibling);
        }
        4 => {
            let wanted = request.arguments.u32()?;
            request.status(OK);
            request.sidecar_post_op(sibling);
            request.out.u32(wanted);
        }
        6 => {
            let offset = request.arguments.u64()? as usize;
            let count = request.arguments.u32()?.min(LARGEST_TRANSFER) as usize;
            match sidecars.content(&fs, sibling) {
                Ok(Some(content)) => {
                    let slice = content.get(offset.min(content.len())..(offset + count).min(content.len())).unwrap_or_default();
                    request.status(OK);
                    request.sidecar_post_op(sibling);
                    request.out.u32(slice.len() as u32).bool(offset + slice.len() >= content.len()).opaque(slice);
                }
                Ok(None) => refuse::refuse(request, procedure, STALE)?,
                Err(e) => refuse::refuse(request, procedure, status_of(&e))?,
            }
        }
        7 => {
            let offset = request.arguments.u64()?;
            request.arguments.u32()?;
            let stable = request.arguments.u32()?;
            let data = request.arguments.opaque(LARGEST_TRANSFER as usize)?;
            crate::trace::write(sibling.0 | SIDECAR_TRACE, offset, data.len(), 0, stable);
            let outcome = sidecars.write(&fs, sibling, offset, data).and_then(|_| if stable == UNSTABLE { Ok(()) } else { sidecars.commit(&fs, sibling) });
            match outcome {
                Ok(()) => {
                    request.status(OK);
                    request.out.bool(false);
                    request.sidecar_post_op(sibling);
                    let committed = if stable == UNSTABLE { UNSTABLE } else { FILE_SYNC };
                    request.out.u32(data.len() as u32).u32(committed).fixed(&request.context.write_verifier);
                }
                Err(e) => refuse::refuse(request, procedure, status_of(&e))?,
            }
        }
        21 => {
            let offset = request.arguments.u64()?;
            let count = request.arguments.u32()?;
            crate::trace::commit(sibling.0 | SIDECAR_TRACE, offset, count);
            match sidecars.commit(&fs, sibling) {
                Ok(()) => {
                    request.status(OK);
                    request.out.bool(false);
                    request.sidecar_post_op(sibling);
                    request.out.fixed(&request.context.write_verifier);
                }
                Err(e) => refuse::refuse(request, procedure, status_of(&e))?,
            }
        }
        _ => refuse::refuse(request, procedure, NOTDIR)?,
    }
    Ok(())
}

pub fn lookup(request: &mut Request, directory: ItemId, sibling: ItemId) {
    let fs = request.context.fs.clone();
    match request.context.sidecars.exists(&fs, sibling) {
        Ok(true) => {
            request.status(OK);
            request.sidecar_handle(sibling);
            request.sidecar_post_op(sibling);
            request.post_op(directory);
        }
        Ok(false) => {
            request.status(NOENT);
            request.post_op(directory);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.post_op(directory);
        }
    }
}

pub fn create(request: &mut Request, directory: ItemId, sibling: ItemId, how: u32, size: Option<u64>) {
    let fs = request.context.fs.clone();
    let sidecars = &request.context.sidecars;
    let exists = sidecars.exists(&fs, sibling).unwrap_or(false);
    if exists && (how == GUARDED || how == EXCLUSIVE) {
        request.status(EXIST);
        request.out.bool(false).bool(false);
        return;
    }
    let outcome = sidecars.create(&fs, sibling).and_then(|_| match size {
        Some(size) => sidecars.truncate(&fs, sibling, size),
        None => Ok(()),
    });
    match outcome {
        Ok(()) => {
            request.status(OK);
            request.out.bool(true);
            request.sidecar_handle(sibling);
            request.sidecar_post_op(sibling);
            request.out.bool(false);
            request.post_op(directory);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.out.bool(false).bool(false);
        }
    }
}

pub fn remove(request: &mut Request, directory: ItemId, sibling: ItemId) {
    let fs = request.context.fs.clone();
    let sidecars = &request.context.sidecars;
    let outcome = match sidecars.exists(&fs, sibling) {
        Ok(true) => sidecars.remove(&fs, sibling).map(|_| OK),
        Ok(false) => Ok(NOENT),
        Err(e) => Err(e),
    };
    request.status(outcome.unwrap_or_else(|e| status_of(&e)));
    request.out.bool(false);
    request.post_op(directory);
}

pub fn rename(request: &mut Request, from: (ItemId, Route), to: (ItemId, Route)) {
    let fs = request.context.fs.clone();
    let sidecars = &request.context.sidecars;
    let status = match (&from.1, &to.1) {
        (Route::MissingSibling, Route::Sidecar(_) | Route::MissingSibling) => OK,
        (Route::Sidecar(source), Route::Sidecar(target)) if source == target => OK,
        (Route::Sidecar(source), Route::Sidecar(target)) => {
            let moved = sidecars.commit(&fs, *source).and_then(|_| sidecars.content(&fs, *source)).and_then(|content| {
                let content = content.unwrap_or_default();
                sidecars.write(&fs, *target, 0, &content)?;
                sidecars.truncate(&fs, *target, content.len() as u64)?;
                sidecars.commit(&fs, *target)?;
                sidecars.remove(&fs, *source)
            });
            moved.map_or_else(|e| status_of(&e), |_| OK)
        }
        _ => INVAL,
    };
    request.status(status);
    request.out.bool(false);
    request.post_op(from.0);
    request.out.bool(false);
    request.post_op(to.0);
}
