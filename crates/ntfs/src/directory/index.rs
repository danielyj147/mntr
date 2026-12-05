use std::cmp::Ordering;

use crate::data::Stream;
use crate::directory::file_name::FileName;
use crate::disk::{apply_fixups, le16, le32, le64, slice};
use crate::error::{Result, corrupt};
use crate::mft::{AttributeType, FileReference};
use crate::volume::{Inode, Volume};

const ENTRY_HAS_CHILD: u16 = 0x0001;
const ENTRY_LAST: u16 = 0x0002;
const NODE_HAS_CHILDREN: u8 = 0x01;
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone)]
pub struct IndexEntry {
    pub reference: FileReference,
    pub flags: u16,
    pub key: Vec<u8>,
    pub child_vcn: Option<u64>,
}

impl IndexEntry {
    pub fn is_last(&self) -> bool {
        self.flags & ENTRY_LAST != 0
    }
}

#[derive(Debug, Clone)]
pub struct IndexNode {
    pub has_children: bool,
    pub entries: Vec<IndexEntry>,
}

#[derive(Debug, Clone)]
pub struct DirectoryEntry {
    pub reference: FileReference,
    pub file_name: FileName,
}

pub struct Index {
    pub block_size: u32,
    pub root: IndexNode,
    allocation: Option<Stream>,
}

impl Index {
    pub fn load(inode: &Inode, name: &[u16]) -> Result<Self> {
        let root_value = match inode.find(AttributeType::INDEX_ROOT, name)?.first() {
            Some(attribute) => attribute.resident_value()?.to_vec(),
            None => return corrupt(format!("record {} has no $INDEX_ROOT", inode.number())),
        };
        let block_size = le32(&root_value, 0x08)?;
        let root = parse_node(&root_value, 0x10)?;
        let allocation = inode.stream(AttributeType::INDEX_ALLOCATION, name)?;
        if root.has_children && allocation.is_none() {
            return corrupt(format!("record {}: large index without $INDEX_ALLOCATION", inode.number()));
        }
        if !block_size.is_power_of_two() || block_size < 512 {
            return corrupt(format!("record {}: index block size {block_size}", inode.number()));
        }
        Ok(Self { block_size, root, allocation })
    }

    pub fn vcn_size(&self, volume: &Volume) -> u64 {
        if self.block_size < volume.cluster_size() { 512 } else { volume.cluster_size() as u64 }
    }

    pub fn read_block(&self, volume: &Volume, vcn: u64) -> Result<IndexNode> {
        let Some(allocation) = &self.allocation else {
            return corrupt("index child referenced without $INDEX_ALLOCATION");
        };
        let mut block = vec![0u8; self.block_size as usize];
        let offset = vcn * self.vcn_size(volume);
        if allocation.read(&volume.disk, volume.cluster_size(), offset, &mut block)? != block.len() {
            return corrupt(format!("index block vcn {vcn} past end of allocation"));
        }
        apply_fixups(&mut block, b"INDX")?;
        let recorded_vcn = le64(&block, 0x10)?;
        if recorded_vcn != vcn {
            return corrupt(format!("index block at vcn {vcn} claims vcn {recorded_vcn}"));
        }
        parse_node(&block, 0x18)
    }

    pub fn entries(&self, volume: &Volume) -> Result<Vec<DirectoryEntry>> {
        self.raw_entries(volume)?.into_iter().map(|entry| Ok(DirectoryEntry { reference: entry.reference, file_name: FileName::parse(&entry.key)? })).collect()
    }

    pub fn raw_entries(&self, volume: &Volume) -> Result<Vec<IndexEntry>> {
        let mut out = Vec::new();
        self.walk(volume, &self.root, 0, &mut out)?;
        Ok(out)
    }

    fn walk(&self, volume: &Volume, node: &IndexNode, depth: usize, out: &mut Vec<IndexEntry>) -> Result<()> {
        if depth > MAX_DEPTH {
            return corrupt("directory index deeper than 32 levels");
        }
        for entry in &node.entries {
            if let Some(vcn) = entry.child_vcn {
                let child = self.read_block(volume, vcn)?;
                self.walk(volume, &child, depth + 1, out)?;
            }
            if !entry.is_last() {
                out.push(entry.clone());
            }
        }
        Ok(())
    }

    pub fn find(&self, volume: &Volume, name: &[u16]) -> Result<Option<FileReference>> {
        let mut node = self.root.clone();
        for _ in 0..MAX_DEPTH {
            let mut next = None;
            let mut fallback = None;
            for entry in &node.entries {
                if entry.is_last() {
                    next = entry.child_vcn;
                    break;
                }
                let candidate = FileName::parse(&entry.key)?;
                match volume.upcase.compare_ignoring_case(name, &candidate.name) {
                    Ordering::Equal if candidate.name == name => return Ok(Some(entry.reference)),
                    Ordering::Equal => {
                        fallback.get_or_insert(entry.reference);
                    }
                    Ordering::Less => {
                        next = entry.child_vcn;
                        break;
                    }
                    Ordering::Greater => {}
                }
            }
            if fallback.is_some() {
                return Ok(fallback);
            }
            match next {
                Some(vcn) => node = self.read_block(volume, vcn)?,
                None => return Ok(None),
            }
        }
        corrupt("directory index deeper than 32 levels")
    }
}

pub fn parse_node(bytes: &[u8], header: usize) -> Result<IndexNode> {
    let entries_offset = le32(bytes, header)? as usize;
    let index_length = le32(bytes, header + 4)? as usize;
    let flags = *bytes.get(header + 12).ok_or_else(|| crate::Error::Corrupt("index header truncated".into()))?;
    let end = header + index_length;
    if end > bytes.len() || entries_offset < 16 {
        return corrupt(format!("index header claims {index_length} bytes in {}-byte node", bytes.len()));
    }
    let mut entries = Vec::new();
    let mut offset = header + entries_offset;
    loop {
        if offset + 16 > end {
            return corrupt("index node has no terminating entry");
        }
        let length = le16(bytes, offset + 8)? as usize;
        let key_length = le16(bytes, offset + 10)? as usize;
        let entry_flags = le16(bytes, offset + 12)?;
        if length < 16 || !length.is_multiple_of(8) || offset + length > end || 16 + key_length > length {
            return corrupt(format!("index entry at {offset} has bad length {length}"));
        }
        let child_vcn = if entry_flags & ENTRY_HAS_CHILD != 0 { Some(le64(bytes, offset + length - 8)?) } else { None };
        let entry = IndexEntry { reference: FileReference(le64(bytes, offset)?), flags: entry_flags, key: slice(bytes, offset + 16, key_length)?.to_vec(), child_vcn };
        let last = entry.is_last();
        entries.push(entry);
        offset += length;
        if last {
            break;
        }
    }
    Ok(IndexNode { has_children: flags & NODE_HAS_CHILDREN != 0, entries })
}
