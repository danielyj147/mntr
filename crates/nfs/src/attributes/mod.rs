use mntr_fs::{Attributes, Kind, Timestamp};

use crate::rpc::Credentials;
use crate::xdr::Encoder;

const REGULAR: u32 = 1;
const DIRECTORY: u32 = 2;
const READ_ONLY_FLAG: u32 = 0x1;
const RECORD_NUMBER: u64 = 0x0000_FFFF_FFFF_FFFF;

pub fn file_id(attributes: &Attributes) -> u64 {
    attributes.id.0 & RECORD_NUMBER
}

fn mode(attributes: &Attributes) -> u32 {
    match (attributes.kind, attributes.flags & READ_ONLY_FLAG != 0) {
        (Kind::Directory, _) => 0o755,
        (Kind::File, false) => 0o644,
        (Kind::File, true) => 0o444,
    }
}

pub fn time(out: &mut Encoder, stamp: Timestamp) {
    let nanos = stamp.unix_nanos().max(0);
    let seconds = (nanos / 1_000_000_000).min(u32::MAX as i128) as u32;
    out.u32(seconds).u32((nanos % 1_000_000_000) as u32);
}

pub fn fattr3(out: &mut Encoder, attributes: &Attributes, owner: Credentials, fsid: u64) {
    out.u32(match attributes.kind {
        Kind::File => REGULAR,
        Kind::Directory => DIRECTORY,
    });
    out.u32(mode(attributes)).u32(attributes.links.max(1) as u32).u32(owner.uid).u32(owner.gid);
    out.u64(attributes.size).u64(attributes.allocated).u32(0).u32(0).u64(fsid).u64(file_id(attributes));
    time(out, attributes.accessed);
    time(out, attributes.modified);
    time(out, attributes.changed);
}

pub fn post_op(out: &mut Encoder, attributes: Option<&Attributes>, owner: Credentials, fsid: u64) {
    match attributes {
        Some(attributes) => {
            out.bool(true);
            fattr3(out, attributes, owner, fsid);
        }
        None => {
            out.bool(false);
        }
    }
}

pub fn pre_op(out: &mut Encoder, attributes: Option<&Attributes>) {
    match attributes {
        Some(attributes) => {
            out.bool(true).u64(attributes.size);
            time(out, attributes.modified);
            time(out, attributes.changed);
        }
        None => {
            out.bool(false);
        }
    }
}

pub const SIDECAR_FILE_ID: u64 = 1 << 62;

pub fn sidecar_fattr3(out: &mut Encoder, sibling: &Attributes, size: u64, owner: Credentials, fsid: u64) {
    out.u32(REGULAR).u32(0o644).u32(1).u32(owner.uid).u32(owner.gid);
    out.u64(size).u64(size).u32(0).u32(0).u64(fsid).u64(file_id(sibling) | SIDECAR_FILE_ID);
    time(out, sibling.accessed);
    time(out, sibling.modified);
    time(out, sibling.changed);
}
