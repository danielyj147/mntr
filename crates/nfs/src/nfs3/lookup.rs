use mntr_fs::Kind;

use super::{OK, Request, status_of};
use crate::xdr::Truncated;

const ACCESS_READ: u32 = 0x01;
const ACCESS_LOOKUP: u32 = 0x02;
const ACCESS_EXECUTE: u32 = 0x20;

pub fn getattr(request: &mut Request) -> Result<(), Truncated> {
    let id = match request.item()? {
        Ok(id) => id,
        Err(status) => {
            return {
                request.status(status);
                Ok(())
            };
        }
    };
    match request.context.fs.attributes(id) {
        Ok(attributes) => {
            request.status(OK);
            request.attributes(&attributes);
        }
        Err(e) => request.status(status_of(&e)),
    }
    Ok(())
}

pub fn lookup(request: &mut Request) -> Result<(), Truncated> {
    let directory = request.item()?;
    let name = request.arguments.string(255)?;
    let directory = match directory {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.post_op_known(None);
            return Ok(());
        }
    };
    crate::trace::name("lookup", &name);
    match super::sidecar::route(request, directory, &name) {
        Ok(super::sidecar::Route::Sidecar(sibling)) => {
            super::sidecar::lookup(request, directory, sibling);
            return Ok(());
        }
        Ok(super::sidecar::Route::MissingSibling) => {
            request.status(super::NOENT);
            request.post_op(directory);
            return Ok(());
        }
        Ok(super::sidecar::Route::Real) => {}
        Err(e) => {
            request.status(status_of(&e));
            request.post_op(directory);
            return Ok(());
        }
    }
    let fs = &request.context.fs;
    let found = match name.as_str() {
        "." => fs.attributes(directory),
        ".." => fs.attributes(directory).and_then(|d| fs.attributes(d.parent)),
        _ => fs.lookup(directory, &name),
    };
    match found {
        Ok(attributes) => {
            request.status(OK);
            request.handle(attributes.id);
            request.post_op_known(Some(&attributes));
            request.post_op(directory);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.post_op(directory);
        }
    }
    Ok(())
}

pub fn access(request: &mut Request) -> Result<(), Truncated> {
    let id = request.item()?;
    let wanted = request.arguments.u32()?;
    let id = match id {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.post_op_known(None);
            return Ok(());
        }
    };
    match request.context.fs.attributes(id) {
        Ok(attributes) => {
            let allowed = match (request.context.fs.is_writable(), attributes.kind) {
                (true, _) => wanted,
                (false, Kind::Directory) => wanted & (ACCESS_READ | ACCESS_LOOKUP | ACCESS_EXECUTE),
                (false, Kind::File) => wanted & (ACCESS_READ | ACCESS_EXECUTE),
            };
            request.status(OK);
            request.post_op_known(Some(&attributes));
            request.out.u32(allowed);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.post_op_known(None);
        }
    }
    Ok(())
}
