use crate::error::{Result, corrupt};

const CHUNK: usize = 4096;

pub fn decompress_unit(input: &[u8], output: &mut [u8]) -> Result<()> {
    output.fill(0);
    let mut position = 0;
    let mut chunk_start = 0;
    while position + 2 <= input.len() && chunk_start < output.len() {
        let header = u16::from_le_bytes([input[position], input[position + 1]]);
        if header == 0 {
            break;
        }
        let payload = (header & 0x0FFF) as usize + 1;
        let end = position + 2 + payload;
        if end > input.len() {
            return corrupt("LZNT1 chunk extends past compressed data");
        }
        let data = &input[position + 2..end];
        let chunk_end = (chunk_start + CHUNK).min(output.len());
        if header & 0x8000 == 0 {
            let len = data.len().min(chunk_end - chunk_start);
            output[chunk_start..chunk_start + len].copy_from_slice(&data[..len]);
        } else {
            decompress_chunk(data, &mut output[chunk_start..chunk_end])?;
        }
        position = end;
        chunk_start += CHUNK;
    }
    Ok(())
}

fn decompress_chunk(data: &[u8], out: &mut [u8]) -> Result<()> {
    let mut i = 0;
    let mut written = 0;
    while i < data.len() {
        let flags = data[i];
        i += 1;
        for bit in 0..8 {
            if i >= data.len() {
                return Ok(());
            }
            if flags & (1 << bit) == 0 {
                if written >= out.len() {
                    return corrupt("LZNT1 literal overflows chunk");
                }
                out[written] = data[i];
                written += 1;
                i += 1;
                continue;
            }
            if i + 2 > data.len() || written == 0 {
                return corrupt("LZNT1 back-reference malformed");
            }
            let token = u16::from_le_bytes([data[i], data[i + 1]]) as usize;
            i += 2;
            let mut shift = 0;
            let mut p = written - 1;
            while p >= 0x10 {
                p >>= 1;
                shift += 1;
            }
            let back = (token >> (12 - shift)) + 1;
            let length = (token & (0x0FFF >> shift)) + 3;
            if back > written || written + length > out.len() {
                return corrupt("LZNT1 back-reference out of range");
            }
            for _ in 0..length {
                out[written] = out[written - back];
                written += 1;
            }
        }
    }
    Ok(())
}
