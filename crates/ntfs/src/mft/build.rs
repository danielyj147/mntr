use crate::data::{Run, encode_runs};
use crate::mft::AttributeType;
use crate::mft::record::{put16, put32, put64};

const RESIDENT_HEADER: usize = 0x18;
const NON_RESIDENT_HEADER: usize = 0x40;

pub fn resident_attribute(kind: AttributeType, name: &[u16], value: &[u8], indexed: bool) -> Vec<u8> {
    let value_offset = (RESIDENT_HEADER + name.len() * 2).next_multiple_of(8);
    let length = (value_offset + value.len()).next_multiple_of(8);
    let mut out = vec![0u8; length];
    header(&mut out, kind, name, false, RESIDENT_HEADER);
    put32(&mut out, 0x10, value.len() as u32);
    put16(&mut out, 0x14, value_offset as u16);
    out[0x16] = indexed as u8;
    out[value_offset..value_offset + value.len()].copy_from_slice(value);
    out
}

#[derive(Debug, Clone)]
pub struct Extent<'a> {
    pub lowest_vcn: u64,
    pub runs: &'a [Run],
    pub allocated_size: u64,
    pub data_size: u64,
    pub initialized_size: u64,
}

pub fn non_resident_attribute(kind: AttributeType, name: &[u16], extent: &Extent) -> Vec<u8> {
    let pairs_offset = (NON_RESIDENT_HEADER + name.len() * 2).next_multiple_of(8);
    let pairs = encode_runs(extent.runs);
    let length = (pairs_offset + pairs.len()).next_multiple_of(8);
    let mut out = vec![0u8; length];
    header(&mut out, kind, name, true, NON_RESIDENT_HEADER);
    let mapped: u64 = extent.runs.iter().map(|r| r.length).sum();
    put64(&mut out, 0x10, extent.lowest_vcn);
    put64(&mut out, 0x18, (extent.lowest_vcn + mapped).wrapping_sub(1));
    put16(&mut out, 0x20, pairs_offset as u16);
    put64(&mut out, 0x28, extent.allocated_size);
    put64(&mut out, 0x30, extent.data_size);
    put64(&mut out, 0x38, extent.initialized_size);
    out[pairs_offset..pairs_offset + pairs.len()].copy_from_slice(&pairs);
    out
}

fn header(out: &mut [u8], kind: AttributeType, name: &[u16], non_resident: bool, name_offset: usize) {
    put32(out, 0x00, kind.0);
    put32(out, 0x04, out.len() as u32);
    out[0x08] = non_resident as u8;
    out[0x09] = name.len() as u8;
    put16(out, 0x0A, name_offset as u16);
    for (i, unit) in name.iter().enumerate() {
        put16(out, name_offset + i * 2, *unit);
    }
}
