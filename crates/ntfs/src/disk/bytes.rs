use crate::error::{Result, corrupt};

pub fn slice(bytes: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    match at.checked_add(len) {
        Some(end) if end <= bytes.len() => Ok(&bytes[at..end]),
        _ => corrupt(format!("read of {len} bytes at {at} past end of {}-byte structure", bytes.len())),
    }
}

pub fn le16(bytes: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(slice(bytes, at, 2)?.try_into().unwrap()))
}

pub fn le32(bytes: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(slice(bytes, at, 4)?.try_into().unwrap()))
}

pub fn le64(bytes: &[u8], at: usize) -> Result<u64> {
    Ok(u64::from_le_bytes(slice(bytes, at, 8)?.try_into().unwrap()))
}

pub fn read_utf16(bytes: &[u8], at: usize, units: usize) -> Result<Vec<u16>> {
    let raw = slice(bytes, at, units * 2)?;
    Ok(raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect())
}
