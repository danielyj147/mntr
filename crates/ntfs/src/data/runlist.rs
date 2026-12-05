use crate::error::{Result, corrupt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub vcn: u64,
    pub lcn: Option<u64>,
    pub length: u64,
}

pub fn decode_runs(mapping_pairs: &[u8], lowest_vcn: u64) -> Result<Vec<Run>> {
    let mut runs = Vec::new();
    let mut position = 0;
    let mut vcn = lowest_vcn;
    let mut lcn: i64 = 0;
    loop {
        let Some(&header) = mapping_pairs.get(position) else {
            return corrupt("mapping pairs not terminated");
        };
        if header == 0 {
            break;
        }
        let length_size = (header & 0x0F) as usize;
        let offset_size = (header >> 4) as usize;
        if !(1..=8).contains(&length_size) || offset_size > 8 {
            return corrupt(format!("mapping pair header {header:#x} invalid"));
        }
        let length_bytes = take(mapping_pairs, position + 1, length_size)?;
        let length = signed(length_bytes);
        if length <= 0 {
            return corrupt("mapping pair has invalid run length");
        }
        let length = length as u64;
        let run_lcn = if offset_size == 0 {
            None
        } else {
            let delta = signed(take(mapping_pairs, position + 1 + length_size, offset_size)?);
            lcn = lcn.checked_add(delta).filter(|l| *l >= 0).ok_or_else(|| crate::Error::Corrupt("mapping pair points before the volume start".into()))?;
            Some(lcn as u64)
        };
        runs.push(Run { vcn, lcn: run_lcn, length });
        vcn = vcn.checked_add(length).ok_or_else(|| crate::Error::Corrupt("run vcn overflow".into()))?;
        position += 1 + length_size + offset_size;
    }
    Ok(runs)
}

pub fn encode_runs(runs: &[Run]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut previous_lcn: i64 = 0;
    for run in runs {
        let length_bytes = minimal_unsigned(run.length);
        let offset_bytes = match run.lcn {
            Some(lcn) => {
                let delta = lcn as i64 - previous_lcn;
                previous_lcn = lcn as i64;
                minimal_signed(delta)
            }
            None => Vec::new(),
        };
        out.push(((offset_bytes.len() as u8) << 4) | length_bytes.len() as u8);
        out.extend_from_slice(&length_bytes);
        out.extend_from_slice(&offset_bytes);
    }
    out.push(0);
    out
}

fn take(bytes: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    bytes.get(at..at + len).map_or_else(|| corrupt("mapping pair truncated"), Ok)
}

fn unsigned(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0u64, |acc, &b| (acc << 8) | b as u64)
}

fn signed(bytes: &[u8]) -> i64 {
    let value = unsigned(bytes);
    let bits = bytes.len() * 8;
    if bits < 64 && value & (1 << (bits - 1)) != 0 { (value | (!0u64 << bits)) as i64 } else { value as i64 }
}

fn minimal_unsigned(value: u64) -> Vec<u8> {
    let mut bytes = value.to_le_bytes().to_vec();
    while bytes.len() > 1 && bytes[bytes.len() - 1] == 0 {
        bytes.pop();
    }
    if bytes[bytes.len() - 1] & 0x80 != 0 {
        bytes.push(0);
    }
    bytes
}

fn minimal_signed(value: i64) -> Vec<u8> {
    let mut bytes = value.to_le_bytes().to_vec();
    while bytes.len() > 1 {
        let last = bytes[bytes.len() - 1];
        let next_sign = bytes[bytes.len() - 2] & 0x80;
        if (last == 0x00 && next_sign == 0) || (last == 0xFF && next_sign != 0) {
            bytes.pop();
        } else {
            break;
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_mixed_runs() {
        let runs = vec![
            Run { vcn: 0, lcn: Some(786432), length: 64 },
            Run { vcn: 64, lcn: None, length: 16 },
            Run { vcn: 80, lcn: Some(1000), length: 200 },
            Run { vcn: 280, lcn: Some(0x1_0000_0000), length: 0x80 },
        ];
        let encoded = encode_runs(&runs);
        assert_eq!(decode_runs(&encoded, 0).unwrap(), runs);
    }

    #[test]
    fn decodes_known_bytes() {
        let bytes = [0x21, 0x18, 0x34, 0x56, 0x00];
        let runs = decode_runs(&bytes, 0).unwrap();
        assert_eq!(runs, vec![Run { vcn: 0, lcn: Some(0x5634), length: 0x18 }]);
    }

    #[test]
    fn negative_delta() {
        let runs = vec![Run { vcn: 0, lcn: Some(5000), length: 8 }, Run { vcn: 8, lcn: Some(10), length: 8 }];
        assert_eq!(decode_runs(&encode_runs(&runs), 0).unwrap(), runs);
    }
}
