use std::collections::VecDeque;

use mntr_fs::{Attributes, FsResult, ItemId};

use super::{OK, Request, status_of};
use crate::attributes::file_id;
use crate::cookies::{self, DOT, DOT_DOT};
use crate::handles;
use crate::xdr::{Encoder, Truncated};

const TOOSMALL: u32 = 10005;
const BAD_COOKIE: u32 = 10003;
const PAGE: usize = 256;
const REPLY_OVERHEAD: usize = 128;

struct Listed {
    name: String,
    id: ItemId,
    cookie: u64,
}

enum Start {
    Beginning { dot: bool, dot_dot: bool },
    After(String),
    Lost,
}

fn start(request: &Request, directory: ItemId, cookie: u64) -> FsResult<Start> {
    Ok(match cookie {
        0 => Start::Beginning { dot: true, dot_dot: true },
        DOT => Start::Beginning { dot: false, dot_dot: true },
        DOT_DOT => Start::Beginning { dot: false, dot_dot: false },
        _ => match request.context.cookies.name(directory, cookie) {
            Some(name) => Start::After(name),
            None => {
                let (all, _) = request.context.fs.read_directory_after(directory, None, usize::MAX)?;
                match all.into_iter().find(|e| cookies::of(&e.name) == cookie) {
                    Some(entry) => Start::After(entry.name),
                    None => Start::Lost,
                }
            }
        },
    })
}

fn listed(page: Vec<mntr_fs::Entry>) -> impl Iterator<Item = Listed> {
    page.into_iter().map(|entry| Listed { cookie: cookies::of(&entry.name), name: entry.name, id: entry.id })
}

fn encode(request: &Request, listed: &Listed, plus: bool) -> (Encoder, usize) {
    let fs = &request.context.fs;
    let attributes: Option<Attributes> = match plus {
        true => fs.attributes(listed.id).ok(),
        false => None,
    };
    let mut entry = Encoder::default();
    let fileid = attributes.as_ref().map(file_id).unwrap_or(listed.id.0 & 0x0000_FFFF_FFFF_FFFF);
    entry.bool(true).u64(fileid).string(&listed.name).u64(listed.cookie);
    let name_cost = entry.bytes.len();
    if plus {
        let context = request.context;
        crate::attributes::post_op(&mut entry, attributes.as_ref(), context.owner, context.fsid);
        let handle: [u8; handles::LENGTH] = context.handles.encode(listed.id);
        entry.bool(true).opaque(&handle);
    }
    (entry, name_cost)
}

pub fn readdir(request: &mut Request, plus: bool) -> Result<(), Truncated> {
    let directory = request.item()?;
    let cookie = request.arguments.u64()?;
    request.arguments.fixed(8)?;
    let (name_budget, byte_budget) = match plus {
        true => (request.arguments.u32()? as usize, request.arguments.u32()? as usize),
        false => {
            let count = request.arguments.u32()? as usize;
            (count, count)
        }
    };
    let directory = match directory {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.post_op_known(None);
            return Ok(());
        }
    };
    let fs = request.context.fs.clone();
    let here = match fs.attributes(directory) {
        Ok(attributes) => attributes,
        Err(e) => {
            request.status(status_of(&e));
            request.post_op_known(None);
            return Ok(());
        }
    };
    let mut pending: VecDeque<Listed> = VecDeque::new();
    let mut after = match start(request, directory, cookie) {
        Ok(Start::Beginning { dot, dot_dot }) => {
            if dot {
                pending.push_back(Listed { name: ".".into(), id: directory, cookie: DOT });
            }
            if dot_dot {
                pending.push_back(Listed { name: "..".into(), id: here.parent, cookie: DOT_DOT });
            }
            None
        }
        Ok(Start::After(name)) => Some(name),
        Ok(Start::Lost) => {
            request.status(BAD_COOKIE);
            request.post_op_known(Some(&here));
            return Ok(());
        }
        Err(e) => {
            request.status(status_of(&e));
            request.post_op_known(Some(&here));
            return Ok(());
        }
    };

    let mut verifier = 0u64;
    let mut exhausted = false;
    let mut entries = Encoder::default();
    let (mut names_used, mut bytes_used) = (0usize, REPLY_OVERHEAD);
    let mut last: Option<Listed> = None;
    let mut eof = false;
    loop {
        let Some(listed) = pending.pop_front() else {
            if exhausted {
                eof = true;
                break;
            }
            match fs.read_directory_after(directory, after.as_deref(), PAGE) {
                Ok((page, stamp)) => {
                    verifier = stamp;
                    exhausted = page.len() < PAGE;
                    after = page.last().map(|e| e.name.clone()).or(after);
                    pending.extend(listed(page));
                    continue;
                }
                Err(e) => {
                    request.status(status_of(&e));
                    request.post_op_known(Some(&here));
                    return Ok(());
                }
            }
        };
        let (entry, name_cost) = encode(request, &listed, plus);
        if names_used + name_cost > name_budget || bytes_used + entry.bytes.len() + 8 > byte_budget {
            if last.is_none() {
                request.status(TOOSMALL);
                request.post_op_known(Some(&here));
                return Ok(());
            }
            break;
        }
        names_used += name_cost;
        bytes_used += entry.bytes.len();
        entries.bytes.extend_from_slice(&entry.bytes);
        last = Some(listed);
    }
    if let Some(last) = last.as_ref().filter(|l| l.cookie > DOT_DOT) {
        request.context.cookies.remember(directory, last.cookie, &last.name);
    }
    if verifier == 0 {
        verifier = fs.read_directory_after(directory, None, 0).map(|(_, stamp)| stamp).unwrap_or(0);
    }
    request.status(OK);
    request.post_op_known(Some(&here));
    request.out.fixed(&verifier.to_be_bytes());
    request.out.bytes.extend_from_slice(&entries.bytes);
    request.out.bool(false).bool(eof);
    Ok(())
}
