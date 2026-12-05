use super::read::LARGEST_TRANSFER;
use super::{OK, Request, status_of};
use crate::xdr::Truncated;

const PREFERRED_TRANSFER: u32 = LARGEST_TRANSFER;
const PREFERRED_DIRECTORY_READ: u32 = 32 << 10;
const HOMOGENEOUS: u32 = 0x08;
const CAN_SET_TIME: u32 = 0x10;
const NTFS_TIME_RESOLUTION_NANOS: u32 = 100;
const LARGEST_FILE: u64 = i64::MAX as u64;
const NAME_MAX: u32 = 255;
const LINK_MAX: u32 = 1024;

pub fn fsstat(request: &mut Request) -> Result<(), Truncated> {
    let id = match request.item()? {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.post_op_known(None);
            return Ok(());
        }
    };
    match request.context.fs.space() {
        Ok(space) => {
            let cluster = space.cluster_size as u64;
            request.status(OK);
            request.post_op(id);
            let files = u32::MAX as u64;
            request.out.u64(space.total_clusters * cluster).u64(space.free_clusters * cluster).u64(space.free_clusters * cluster);
            request.out.u64(files).u64(files).u64(files).u32(0);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.post_op(id);
        }
    }
    Ok(())
}

pub fn fsinfo(request: &mut Request) -> Result<(), Truncated> {
    let id = match request.item()? {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.post_op_known(None);
            return Ok(());
        }
    };
    request.status(OK);
    request.post_op(id);
    request.out.u32(LARGEST_TRANSFER).u32(PREFERRED_TRANSFER).u32(4096);
    request.out.u32(LARGEST_TRANSFER).u32(PREFERRED_TRANSFER).u32(4096);
    request.out.u32(PREFERRED_DIRECTORY_READ).u64(LARGEST_FILE).u32(0).u32(NTFS_TIME_RESOLUTION_NANOS);
    request.out.u32(HOMOGENEOUS | CAN_SET_TIME);
    Ok(())
}

pub fn pathconf(request: &mut Request) -> Result<(), Truncated> {
    let id = match request.item()? {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.post_op_known(None);
            return Ok(());
        }
    };
    request.status(OK);
    request.post_op(id);
    request.out.u32(LINK_MAX).u32(NAME_MAX).bool(true).bool(true).bool(true).bool(true);
    Ok(())
}
