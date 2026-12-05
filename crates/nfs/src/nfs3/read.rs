use super::{OK, Request, status_of};
use crate::xdr::Truncated;

pub const LARGEST_TRANSFER: u32 = 1 << 20;

pub fn read(request: &mut Request) -> Result<(), Truncated> {
    let id = request.item()?;
    let offset = request.arguments.u64()?;
    let count = request.arguments.u32()?.min(LARGEST_TRANSFER);
    let id = match id {
        Ok(id) => id,
        Err(status) => {
            request.status(status);
            request.post_op_known(None);
            return Ok(());
        }
    };
    crate::trace::read(id.0, offset, count);
    let mut data = vec![0u8; count as usize];
    let fs = &request.context.fs;
    match fs.read(id, offset, &mut data) {
        Ok(got) => {
            let attributes = fs.attributes(id).ok();
            let size = attributes.as_ref().map_or(0, |a| a.size);
            request.status(OK);
            request.post_op_known(attributes.as_ref());
            request.out.u32(got as u32).bool(offset + got as u64 >= size).opaque(&data[..got]);
        }
        Err(e) => {
            request.status(status_of(&e));
            request.post_op(id);
        }
    }
    Ok(())
}
