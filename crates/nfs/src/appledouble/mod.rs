const MAGIC: u32 = 0x0005_1607;
const VERSION: u32 = 0x0002_0000;
const FILLER: &[u8; 16] = b"Mac OS X        ";
const RESOURCE_FORK: u32 = 2;
const FINDER_INFO: u32 = 9;
const ENTRIES_AT: usize = 26;
const FINDER_INFO_AT: usize = 50;
const FINDER_INFO_LENGTH: usize = 32;
const ATTRIBUTES_HEADER_AT: usize = 84;
const ATTRIBUTES_MAGIC: &[u8; 4] = b"ATTR";
const ATTRIBUTE_ENTRIES_AT: usize = 120;
const KERNEL_HEADER_REGION: usize = 4096 - EMPTY_RESOURCE_FORK.len();
const LARGEST_NAME: usize = 127;

pub const EMPTY_RESOURCE_FORK: [u8; 286] = empty_resource_fork();

const fn empty_resource_fork() -> [u8; 286] {
    let mut fork = [0u8; 286];
    let head: [u8; 16] = [0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0x1e];
    let message = b"This resource fork intentionally left blank   ";
    let tail: [u8; 30] = [0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0x1e, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x1c, 0, 0x1e, 0xff, 0xff];
    let mut i = 0;
    while i < 16 {
        fork[i] = head[i];
        i += 1;
    }
    let mut j = 0;
    while j < message.len() {
        fork[16 + j] = message[j];
        j += 1;
    }
    let mut k = 0;
    while k < 30 {
        fork[256 + k] = tail[k];
        k += 1;
    }
    fork
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Contents {
    pub finder_info: Option<[u8; FINDER_INFO_LENGTH]>,
    pub attributes: Vec<(String, Vec<u8>)>,
    pub resource_fork: Option<Vec<u8>>,
}

impl Contents {
    pub fn is_empty(&self) -> bool {
        self.finder_info.is_none() && self.attributes.is_empty() && self.resource_fork.is_none()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Malformed;

fn be32(bytes: &[u8], at: usize) -> Result<u32, Malformed> {
    bytes.get(at..at + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap())).ok_or(Malformed)
}

fn be16(bytes: &[u8], at: usize) -> Result<u16, Malformed> {
    bytes.get(at..at + 2).map(|b| u16::from_be_bytes(b.try_into().unwrap())).ok_or(Malformed)
}

fn span(bytes: &[u8], offset: u32, length: u32) -> Result<&[u8], Malformed> {
    let (start, end) = (offset as usize, offset as usize + length as usize);
    bytes.get(start..end).ok_or(Malformed)
}

pub fn decode(bytes: &[u8]) -> Result<Contents, Malformed> {
    if be32(bytes, 0)? != MAGIC || be32(bytes, 4)? != VERSION {
        return Err(Malformed);
    }
    let mut contents = Contents::default();
    let count = be16(bytes, 24)? as usize;
    for index in 0..count.min(16) {
        let at = ENTRIES_AT + index * 12;
        let (kind, offset, length) = (be32(bytes, at)?, be32(bytes, at + 4)?, be32(bytes, at + 8)?);
        match kind {
            FINDER_INFO if length as usize >= FINDER_INFO_LENGTH => {
                let info: [u8; FINDER_INFO_LENGTH] = span(bytes, offset, FINDER_INFO_LENGTH as u32)?.try_into().unwrap();
                contents.finder_info = Some(info).filter(|i| i.iter().any(|&b| b != 0));
                if offset as usize == FINDER_INFO_AT && bytes.get(ATTRIBUTES_HEADER_AT..ATTRIBUTES_HEADER_AT + 4) == Some(ATTRIBUTES_MAGIC) {
                    contents.attributes = attributes(bytes)?;
                }
            }
            RESOURCE_FORK if length > 0 => {
                let fork = span(bytes, offset, length)?;
                if fork != EMPTY_RESOURCE_FORK {
                    contents.resource_fork = Some(fork.to_vec());
                }
            }
            _ => {}
        }
    }
    Ok(contents)
}

pub fn decode_complete(bytes: &[u8]) -> Result<Contents, Malformed> {
    let contents = decode(bytes)?;
    let count = be16(bytes, 24)? as usize;
    if count > 16 {
        return Err(Malformed);
    }
    for index in 0..count {
        let at = ENTRIES_AT + index * 12;
        let (kind, offset, length) = (be32(bytes, at)?, be32(bytes, at + 4)?, be32(bytes, at + 8)?);
        span(bytes, offset, length)?;
        match kind {
            RESOURCE_FORK => {}
            FINDER_INFO if length as usize <= FINDER_INFO_LENGTH => {}
            FINDER_INFO if offset as usize == FINDER_INFO_AT && bytes.get(ATTRIBUTES_HEADER_AT..ATTRIBUTES_HEADER_AT + 4) == Some(ATTRIBUTES_MAGIC) => {}
            FINDER_INFO => {
                let extra = span(bytes, offset + FINDER_INFO_LENGTH as u32, length - FINDER_INFO_LENGTH as u32)?;
                if extra.iter().any(|&b| b != 0) {
                    return Err(Malformed);
                }
            }
            _ => return Err(Malformed),
        }
    }
    let names_round_trip = contents.attributes.iter().all(|(name, _)| !name.is_empty() && !name.contains('\u{FFFD}'));
    let unique = contents.attributes.iter().map(|(name, _)| name).collect::<std::collections::HashSet<_>>().len() == contents.attributes.len();
    match names_round_trip && unique {
        true => Ok(contents),
        false => Err(Malformed),
    }
}

fn attributes(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, Malformed> {
    let count = be16(bytes, ATTRIBUTES_HEADER_AT + 34)? as usize;
    let mut at = ATTRIBUTE_ENTRIES_AT;
    let mut found = Vec::with_capacity(count);
    for _ in 0..count {
        let (offset, length) = (be32(bytes, at)?, be32(bytes, at + 4)?);
        let name_length = *bytes.get(at + 10).ok_or(Malformed)? as usize;
        let name = bytes.get(at + 11..at + 11 + name_length).ok_or(Malformed)?;
        let name = String::from_utf8_lossy(name.strip_suffix(&[0]).unwrap_or(name)).into_owned();
        found.push((name, span(bytes, offset, length)?.to_vec()));
        at = (at + 11 + name_length).next_multiple_of(4);
    }
    Ok(found)
}

pub fn encoded_size<'a>(attributes: impl IntoIterator<Item = (&'a str, u64)>, resource_fork: u64) -> u64 {
    let (mut entries, mut data) = (0u64, 0u64);
    for (name, length) in attributes.into_iter().filter(|(name, _)| !name.is_empty() && name.len() <= LARGEST_NAME) {
        entries += (11 + name.len() as u64 + 1).next_multiple_of(4);
        data += length;
    }
    let header_region = (ATTRIBUTE_ENTRIES_AT as u64 + entries + data).max(KERNEL_HEADER_REGION as u64);
    header_region + if resource_fork > 0 { resource_fork } else { EMPTY_RESOURCE_FORK.len() as u64 }
}

pub fn encode(contents: &Contents) -> Vec<u8> {
    let attributes: Vec<&(String, Vec<u8>)> = contents.attributes.iter().filter(|(name, _)| !name.is_empty() && name.len() <= LARGEST_NAME).collect();
    let entry_sizes: Vec<usize> = attributes.iter().map(|(name, _)| (11 + name.len() + 1).next_multiple_of(4)).collect();
    let data_start = ATTRIBUTE_ENTRIES_AT + entry_sizes.iter().sum::<usize>();
    let data_length: usize = attributes.iter().map(|(_, value)| value.len()).sum();
    let header_region = (data_start + data_length).max(KERNEL_HEADER_REGION);
    let fork: &[u8] = contents.resource_fork.as_deref().unwrap_or(&EMPTY_RESOURCE_FORK);

    let mut out = vec![0u8; header_region];
    let put32 = |out: &mut Vec<u8>, at: usize, value: u32| out[at..at + 4].copy_from_slice(&value.to_be_bytes());
    put32(&mut out, 0, MAGIC);
    put32(&mut out, 4, VERSION);
    out[8..24].copy_from_slice(FILLER);
    out[24..26].copy_from_slice(&2u16.to_be_bytes());
    put32(&mut out, ENTRIES_AT, FINDER_INFO);
    put32(&mut out, ENTRIES_AT + 4, FINDER_INFO_AT as u32);
    put32(&mut out, ENTRIES_AT + 8, (header_region - FINDER_INFO_AT) as u32);
    put32(&mut out, ENTRIES_AT + 12, RESOURCE_FORK);
    put32(&mut out, ENTRIES_AT + 16, header_region as u32);
    put32(&mut out, ENTRIES_AT + 20, fork.len() as u32);
    if let Some(info) = contents.finder_info {
        out[FINDER_INFO_AT..FINDER_INFO_AT + FINDER_INFO_LENGTH].copy_from_slice(&info);
    }
    out[ATTRIBUTES_HEADER_AT..ATTRIBUTES_HEADER_AT + 4].copy_from_slice(ATTRIBUTES_MAGIC);
    put32(&mut out, ATTRIBUTES_HEADER_AT + 8, header_region as u32);
    put32(&mut out, ATTRIBUTES_HEADER_AT + 12, data_start as u32);
    put32(&mut out, ATTRIBUTES_HEADER_AT + 16, data_length as u32);
    out[ATTRIBUTES_HEADER_AT + 34..ATTRIBUTES_HEADER_AT + 36].copy_from_slice(&(attributes.len() as u16).to_be_bytes());
    let (mut entry_at, mut data_at) = (ATTRIBUTE_ENTRIES_AT, data_start);
    for ((name, value), size) in attributes.iter().zip(&entry_sizes) {
        put32(&mut out, entry_at, data_at as u32);
        put32(&mut out, entry_at + 4, value.len() as u32);
        out[entry_at + 10] = (name.len() + 1) as u8;
        out[entry_at + 11..entry_at + 11 + name.len()].copy_from_slice(name.as_bytes());
        out[data_at..data_at + value.len()].copy_from_slice(value);
        entry_at += size;
        data_at += value.len();
    }
    out.extend_from_slice(fork);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/src/appledouble/fixtures/{name}.bin", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn names(contents: &Contents) -> Vec<&str> {
        contents.attributes.iter().map(|(n, _)| n.as_str()).collect()
    }

    #[test]
    fn decodes_what_the_kernel_writes() {
        let provenance = decode(&fixture("provenance")).unwrap();
        assert_eq!(names(&provenance), ["com.apple.provenance"]);
        assert_eq!((provenance.finder_info, provenance.resource_fork.is_none()), (None, true));

        let user = decode(&fixture("user")).unwrap();
        assert_eq!(names(&user), ["com.apple.provenance", "com.example.colour"]);
        assert_eq!(user.attributes[1].1, b"blue");

        let finder = decode(&fixture("finder")).unwrap();
        assert_eq!(&finder.finder_info.unwrap()[..8], b"TEXTttxt");

        let tags = decode(&fixture("tags")).unwrap();
        assert!(names(&tags).contains(&"com.apple.metadata:_kMDItemUserTags"));

        let fork = decode(&fixture("rsrc")).unwrap();
        assert_eq!(fork.resource_fork.as_ref().map(Vec::len), Some(3000));
    }

    #[test]
    fn reproduces_the_kernel_layout_byte_for_byte() {
        for name in ["provenance", "user", "finder", "tags", "rsrc"] {
            let original = fixture(name);
            assert_eq!(encode(&decode(&original).unwrap()), original, "{name}");
        }
    }

    #[test]
    fn round_trips_large_attribute_sets() {
        let contents = Contents { finder_info: Some([7; 32]), attributes: (0..40).map(|i| (format!("org.example.attribute-{i}"), vec![i as u8; 200])).collect(), resource_fork: Some(vec![9; 70_000]) };
        assert_eq!(decode(&encode(&contents)).unwrap(), contents);
    }

    #[test]
    fn complete_decoding_accepts_kernel_files_and_refuses_partial_understanding() {
        for name in ["provenance", "user", "finder", "tags", "rsrc"] {
            assert_eq!(decode_complete(&fixture(name)), decode(&fixture(name)), "{name}");
        }
        let mut unknown_entry = fixture("user");
        unknown_entry[ENTRIES_AT + 12..ENTRIES_AT + 16].copy_from_slice(&4u32.to_be_bytes());
        assert!(decode(&unknown_entry).is_ok());
        assert_eq!(decode_complete(&unknown_entry), Err(Malformed));
        let mut hidden_attributes = fixture("user");
        hidden_attributes[ATTRIBUTES_HEADER_AT..ATTRIBUTES_HEADER_AT + 4].copy_from_slice(b"XXXX");
        assert!(decode(&hidden_attributes).is_ok_and(|c| c.attributes.is_empty()));
        assert_eq!(decode_complete(&hidden_attributes), Err(Malformed));
    }

    #[test]
    fn encoded_size_matches_encoding() {
        for name in ["provenance", "user", "finder", "tags", "rsrc"] {
            let contents = decode(&fixture(name)).unwrap();
            let fork = contents.resource_fork.as_ref().map_or(0, |f| f.len() as u64);
            let size = encoded_size(contents.attributes.iter().map(|(n, v)| (n.as_str(), v.len() as u64)), fork);
            assert_eq!(size, encode(&contents).len() as u64, "{name}");
        }
        let big = Contents { finder_info: None, attributes: (0..40).map(|i| (format!("org.example.a-{i}"), vec![1; 300])).collect(), resource_fork: Some(vec![2; 5000]) };
        assert_eq!(encoded_size(big.attributes.iter().map(|(n, v)| (n.as_str(), v.len() as u64)), 5000), encode(&big).len() as u64);
    }

    #[test]
    fn refuses_foreign_bytes() {
        assert_eq!(decode(b"not appledouble at all, nope"), Err(Malformed));
    }
}
