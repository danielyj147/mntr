use super::Request;
use crate::xdr::Truncated;

fn empty_words(procedure: u32) -> usize {
    match procedure {
        1 => 0,
        3..=6 | 16..=20 => 1,
        14 => 4,
        15 => 3,
        _ => 2,
    }
}

pub fn refuse(request: &mut Request, procedure: u32, status: u32) -> Result<(), Truncated> {
    request.status(status);
    for _ in 0..empty_words(procedure) {
        request.out.bool(false);
    }
    Ok(())
}
