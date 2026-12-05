use crate::disk::bytes::le16;
use crate::error::{Result, corrupt};

const STRIDE: usize = 512;

pub fn apply_fixups(block: &mut [u8], magic: &[u8; 4]) -> Result<()> {
    if &block[0..4] != magic {
        let found = String::from_utf8_lossy(&block[0..4]).into_owned();
        return corrupt(format!("expected {} block, found {found:?}", String::from_utf8_lossy(magic)));
    }
    let (array, count) = update_sequence_array(block)?;
    let sequence = le16(block, array)?;
    for index in 1..count {
        let tail = index * STRIDE - 2;
        if le16(block, tail)? != sequence {
            return corrupt(format!("torn multi-sector write in sector {index} of {} block", String::from_utf8_lossy(magic)));
        }
        let saved = array + index * 2;
        block.copy_within(saved..saved + 2, tail);
    }
    Ok(())
}

pub fn protect_fixups(block: &mut [u8]) -> Result<()> {
    let (array, count) = update_sequence_array(block)?;
    let next = match le16(block, array)?.wrapping_add(1) {
        0 | 0xFFFF => 1,
        n => n,
    };
    block[array..array + 2].copy_from_slice(&next.to_le_bytes());
    for index in 1..count {
        let tail = index * STRIDE - 2;
        let saved = array + index * 2;
        block.copy_within(tail..tail + 2, saved);
        block[tail..tail + 2].copy_from_slice(&next.to_le_bytes());
    }
    Ok(())
}

fn update_sequence_array(block: &[u8]) -> Result<(usize, usize)> {
    let array = le16(block, 4)? as usize;
    let count = le16(block, 6)? as usize;
    if count == 0 || (count - 1) * STRIDE != block.len() || !array.is_multiple_of(2) || array + count * 2 > block.len() {
        return corrupt(format!("invalid update sequence array (offset {array}, count {count}) for {}-byte block", block.len()));
    }
    Ok((array, count))
}
