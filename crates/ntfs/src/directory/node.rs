use crate::disk::{le16, le32, le64, protect_fixups};
use crate::error::{Result, corrupt};
use crate::mft::record::{put16, put32, put64};

const ENTRY_HEADER: usize = 0x10;
const NODE_HEADER: usize = 0x10;
const HAS_CHILD: u16 = 0x01;
const LAST: u16 = 0x02;
const BLOCK_NODE_HEADER_AT: usize = 0x18;
const BLOCK_UPDATE_SEQUENCE_AT: usize = 0x28;
pub const ROOT_NODE_HEADER_AT: usize = 0x10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeEntry {
    pub data: u64,
    pub key: Vec<u8>,
    pub child: Option<u64>,
}

impl NodeEntry {
    pub fn leaf(data: u64, key: Vec<u8>) -> Self {
        Self { data, key, child: None }
    }

    fn encoded_len(&self) -> usize {
        (ENTRY_HEADER + self.key.len()).next_multiple_of(8) + if self.child.is_some() { 8 } else { 0 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub entries: Vec<NodeEntry>,
    pub end_child: Option<u64>,
}

impl Node {
    pub fn empty_leaf() -> Self {
        Self { entries: Vec::new(), end_child: None }
    }

    pub fn has_children(&self) -> bool {
        self.end_child.is_some()
    }

    pub fn child_at(&self, position: usize) -> Option<u64> {
        match self.entries.get(position) {
            Some(entry) => entry.child,
            None => self.end_child,
        }
    }

    pub fn set_child_at(&mut self, position: usize, child: u64) {
        match self.entries.get_mut(position) {
            Some(entry) => entry.child = Some(child),
            None => self.end_child = Some(child),
        }
    }

    pub fn entries_len(&self) -> usize {
        self.entries.iter().map(NodeEntry::encoded_len).sum::<usize>() + ENTRY_HEADER + if self.has_children() { 8 } else { 0 }
    }

    pub fn parse(bytes: &[u8], header: usize) -> Result<Self> {
        let entries_offset = le32(bytes, header)? as usize;
        let index_length = le32(bytes, header + 4)? as usize;
        let has_children = bytes.get(header + 12).is_some_and(|f| f & 1 != 0);
        let end = header + index_length;
        if end > bytes.len() || entries_offset < NODE_HEADER {
            return corrupt(format!("index node claims {index_length} bytes in {}", bytes.len()));
        }
        let mut node = Node::empty_leaf();
        let mut offset = header + entries_offset;
        loop {
            if offset + ENTRY_HEADER > end {
                return corrupt("index node has no terminating entry");
            }
            let length = le16(bytes, offset + 8)? as usize;
            let key_length = le16(bytes, offset + 10)? as usize;
            let flags = le16(bytes, offset + 12)?;
            if length < ENTRY_HEADER || !length.is_multiple_of(8) || offset + length > end || ENTRY_HEADER + key_length > length {
                return corrupt(format!("index entry at {offset} has bad length {length}"));
            }
            let child = if flags & HAS_CHILD != 0 { Some(le64(bytes, offset + length - 8)?) } else { None };
            if child.is_some() != has_children {
                return corrupt("index entry child pointer disagrees with node flags");
            }
            if flags & LAST != 0 {
                node.end_child = child;
                return Ok(node);
            }
            node.entries.push(NodeEntry { data: le64(bytes, offset)?, key: bytes[offset + ENTRY_HEADER..offset + ENTRY_HEADER + key_length].to_vec(), child });
            offset += length;
        }
    }

    fn encode_entries(&self, out: &mut Vec<u8>) {
        let child_flag = if self.has_children() { HAS_CHILD } else { 0 };
        for entry in &self.entries {
            let at = out.len();
            out.resize(at + entry.encoded_len(), 0);
            put64(out, at, entry.data);
            put16(out, at + 8, entry.encoded_len() as u16);
            put16(out, at + 10, entry.key.len() as u16);
            put16(out, at + 12, child_flag);
            out[at + ENTRY_HEADER..at + ENTRY_HEADER + entry.key.len()].copy_from_slice(&entry.key);
            if let Some(child) = entry.child {
                let end = out.len();
                put64(out, end - 8, child);
            }
        }
        let at = out.len();
        let end_len = ENTRY_HEADER + if self.has_children() { 8 } else { 0 };
        out.resize(at + end_len, 0);
        put16(out, at + 8, end_len as u16);
        put16(out, at + 12, child_flag | LAST);
        if let Some(child) = self.end_child {
            put64(out, at + ENTRY_HEADER, child);
        }
    }

    pub fn encode_root(&self, root_header: &[u8]) -> Vec<u8> {
        let mut out = root_header[..ROOT_NODE_HEADER_AT].to_vec();
        out.resize(ROOT_NODE_HEADER_AT + NODE_HEADER, 0);
        self.encode_entries(&mut out);
        let length = (out.len() - ROOT_NODE_HEADER_AT) as u32;
        put32(&mut out, ROOT_NODE_HEADER_AT, NODE_HEADER as u32);
        put32(&mut out, ROOT_NODE_HEADER_AT + 4, length);
        put32(&mut out, ROOT_NODE_HEADER_AT + 8, length);
        out[ROOT_NODE_HEADER_AT + 12] = self.has_children() as u8;
        out
    }

    pub fn block_capacity(block_size: usize) -> usize {
        block_size - BLOCK_NODE_HEADER_AT - first_block_entry(block_size)
    }

    pub fn encode_block(&self, vcn: u64, block_size: usize) -> Result<Vec<u8>> {
        let entries_at = BLOCK_NODE_HEADER_AT + first_block_entry(block_size);
        let mut out = vec![0u8; entries_at];
        out[0..4].copy_from_slice(b"INDX");
        put16(&mut out, 0x04, BLOCK_UPDATE_SEQUENCE_AT as u16);
        put16(&mut out, 0x06, (block_size / 512 + 1) as u16);
        put64(&mut out, 0x10, vcn);
        put16(&mut out, BLOCK_UPDATE_SEQUENCE_AT, 1);
        self.encode_entries(&mut out);
        if out.len() > block_size {
            return corrupt(format!("index node of {} bytes exceeds {block_size}-byte block", out.len()));
        }
        let length = (out.len() - BLOCK_NODE_HEADER_AT) as u32;
        out.resize(block_size, 0);
        put32(&mut out, BLOCK_NODE_HEADER_AT, first_block_entry(block_size) as u32);
        put32(&mut out, BLOCK_NODE_HEADER_AT + 4, length);
        put32(&mut out, BLOCK_NODE_HEADER_AT + 8, (block_size - BLOCK_NODE_HEADER_AT) as u32);
        out[BLOCK_NODE_HEADER_AT + 12] = self.has_children() as u8;
        protect_fixups(&mut out)?;
        Ok(out)
    }
}

fn first_block_entry(block_size: usize) -> usize {
    (BLOCK_UPDATE_SEQUENCE_AT + 2 * (block_size / 512 + 1)).next_multiple_of(8) - BLOCK_NODE_HEADER_AT
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::apply_fixups;

    fn sample(children: bool) -> Node {
        let child = |v| if children { Some(v) } else { None };
        Node {
            entries: vec![NodeEntry { data: 0x0001_0000_0000_0040, key: vec![1; 0x52], child: child(4) }, NodeEntry { data: 0x0002_0000_0000_0041, key: vec![2; 0x5A], child: child(8) }],
            end_child: child(12),
        }
    }

    #[test]
    fn block_round_trip_matches_windows_layout() {
        for children in [false, true] {
            let node = sample(children);
            let mut block = node.encode_block(7, 4096).unwrap();
            apply_fixups(&mut block, b"INDX").unwrap();
            assert_eq!(le32(&block, 0x18).unwrap(), 0x28);
            assert_eq!(le32(&block, 0x20).unwrap(), 4072);
            assert_eq!(le64(&block, 0x10).unwrap(), 7);
            assert_eq!(le32(&block, 0x1C).unwrap() as usize, 0x28 + node.entries_len());
            assert_eq!(Node::parse(&block, 0x18).unwrap(), node);
        }
    }

    #[test]
    fn root_round_trip_keeps_attribute_header() {
        let header = [0x30, 0, 0, 0, 1, 0, 0, 0, 0, 0x10, 0, 0, 1, 0, 0, 0];
        let node = sample(true);
        let value = node.encode_root(&header);
        assert_eq!(&value[..16], &header);
        assert_eq!(le32(&value, 0x14).unwrap(), le32(&value, 0x18).unwrap());
        assert_eq!(Node::parse(&value, ROOT_NODE_HEADER_AT).unwrap(), node);
        let empty = Node::empty_leaf().encode_root(&header);
        assert_eq!(empty.len(), 0x30);
    }
}
