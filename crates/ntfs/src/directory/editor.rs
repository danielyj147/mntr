use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use crate::Volume;
use crate::data::{Run, Stream};
use crate::directory::file_name::FileName;
use crate::directory::node::{Node, NodeEntry, ROOT_NODE_HEADER_AT};
use crate::disk::{apply_fixups, le32, le64};
use crate::error::{Error, Result, corrupt};
use crate::mft::{AttributeType, Extent, FileRecord, non_resident_attribute, resident_attribute};
use crate::transaction::DeferredFree;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NodeId {
    Root,
    Block(u64),
}

type Path = Vec<(NodeId, usize)>;

enum Removal {
    Done(NodeEntry),
    ReclaimedEmptyLeaf,
}

pub struct IndexEditor<'v> {
    volume: &'v Volume,
    directory: u64,
    homes: Vec<FileRecord>,
    touched: BTreeSet<usize>,
    original_root: Vec<u8>,
    name: Vec<u16>,
    root_header: Vec<u8>,
    block_size: usize,
    vcn_size: u64,
    root: Node,
    blocks: BTreeMap<u64, Node>,
    fresh: BTreeSet<u64>,
    changed: BTreeMap<u64, usize>,
    root_changed: bool,
    allocation_changed: bool,
    freed: BTreeSet<u64>,
    moves: Vec<(NodeId, NodeId)>,
    reached: Vec<(u64, u64)>,
}

const ROOT_SLACK: usize = 120;
const MOST_BLOCKS_PER_GROWTH: u64 = 16;

impl<'v> IndexEditor<'v> {
    pub fn open(volume: &'v Volume, directory: u64, name: &[u16]) -> Result<Self> {
        let inode = volume.inode(directory)?;
        if inode.base.is_extension() || !inode.base.in_use() {
            return Err(Error::NotFound);
        }
        let homes: Vec<FileRecord> = std::iter::once(inode.base).chain(inode.extensions).collect();
        let mut root_slot = None;
        for record in &homes {
            if let Some(slot) = record.slot(AttributeType::INDEX_ROOT, name)? {
                root_slot = Some((record, slot));
            }
            if let Some(bitmap) = record.slot(AttributeType::BITMAP, name)?
                && record.bytes()[bitmap.offset + 8] != 0
            {
                return Err(Error::Unsupported(format!("directory record {directory} has a non-resident index bitmap")));
            }
        }
        let (record, slot) = root_slot.ok_or(Error::NotADirectory)?;
        let mut reached = Vec::new();
        for home in &homes {
            reached.extend(volume.record_extents(home.number)?);
        }
        let value = attribute_value(record, slot.offset)?;
        let block_size = le32(&value, 0x08)? as usize;
        if !block_size.is_power_of_two() || block_size < 512 {
            return corrupt(format!("record {directory}: index block size {block_size}"));
        }
        let cluster = volume.cluster_size() as usize;
        let vcn_size = if block_size < cluster { 512 } else { cluster as u64 };
        Ok(Self {
            volume,
            original_root: value.clone(),
            root_header: value[..ROOT_NODE_HEADER_AT].to_vec(),
            root: Node::parse(&value, ROOT_NODE_HEADER_AT)?,
            directory,
            touched: BTreeSet::new(),
            homes,
            name: name.to_vec(),
            block_size,
            vcn_size,
            blocks: BTreeMap::new(),
            fresh: BTreeSet::new(),
            changed: BTreeMap::new(),
            root_changed: false,
            allocation_changed: false,
            freed: BTreeSet::new(),
            moves: Vec::new(),
            reached,
        })
    }

    pub fn find(&mut self, key: &[u8]) -> Result<Option<NodeEntry>> {
        let (path, found) = self.descend(key)?;
        Ok(if found { Some(self.entry_at(path.last().unwrap())?.clone()) } else { None })
    }

    pub fn entries(&mut self) -> Result<Vec<NodeEntry>> {
        let mut out = Vec::new();
        self.collect(NodeId::Root, 0, &mut out)?;
        Ok(out)
    }

    pub fn insert(&mut self, entry: NodeEntry) -> Result<()> {
        self.insert_from(entry, None)
    }

    fn insert_from(&mut self, entry: NodeEntry, source: Option<NodeId>) -> Result<()> {
        let (mut path, found) = self.descend(&entry.key)?;
        if found {
            return Err(Error::Exists);
        }
        let (id, position) = path.pop().unwrap();
        self.node_mut(id)?.entries.insert(position, entry);
        self.mark(id, path.len());
        if let Some(source) = source {
            self.moves.push((source, id));
        }
        self.grow(id, path)
    }

    pub fn replace_key(&mut self, key: &[u8], new_key: Vec<u8>, data: u64) -> Result<()> {
        let (mut path, found) = self.descend(key)?;
        if !found {
            return Err(Error::NotFound);
        }
        let (id, position) = path.pop().unwrap();
        let entry = &mut self.node_mut(id)?.entries[position];
        entry.key = new_key;
        entry.data = data;
        self.mark(id, path.len());
        self.grow(id, path)
    }

    pub fn remove(&mut self, key: &[u8]) -> Result<NodeEntry> {
        for _ in 0..64 {
            match self.try_remove(key)? {
                Removal::Done(entry) => return Ok(entry),
                Removal::ReclaimedEmptyLeaf => continue,
            }
        }
        corrupt("index removal did not converge")
    }

    fn try_remove(&mut self, key: &[u8]) -> Result<Removal> {
        let (mut path, found) = self.descend(key)?;
        if !found {
            return Err(Error::NotFound);
        }
        let (id, position) = path.pop().unwrap();
        let depth = path.len();
        let node = self.node(id)?;
        let removed = node.entries[position].clone();
        if !node.has_children() {
            self.node_mut(id)?.entries.remove(position);
            self.mark(id, depth);
            self.reclaim_if_empty(id, path)?;
            return Ok(Removal::Done(removed));
        }
        let mut leaf_path = path.clone();
        leaf_path.push((id, position));
        let mut cursor = removed.child.expect("internal entry has a child");
        loop {
            let child = self.node(NodeId::Block(cursor))?;
            let last = child.entries.len();
            leaf_path.push((NodeId::Block(cursor), last));
            match child.end_child {
                Some(next) => cursor = next,
                None => break,
            }
        }
        let (leaf_id, leaf_len) = leaf_path.pop().unwrap();
        if leaf_len == 0 {
            self.reclaim_if_empty(leaf_id, leaf_path)?;
            return Ok(Removal::ReclaimedEmptyLeaf);
        }
        let predecessor = self.node_mut(leaf_id)?.entries.pop().unwrap();
        self.mark(leaf_id, leaf_path.len());
        let replacement = predecessor.key.clone();
        let target = &mut self.node_mut(id)?.entries[position];
        target.key = predecessor.key;
        target.data = predecessor.data;
        self.mark(id, depth);
        self.moves.push((leaf_id, id));
        self.reclaim_if_empty(leaf_id, leaf_path)?;
        let (mut path, found) = self.descend(&replacement)?;
        if found {
            let (holder, _) = path.pop().unwrap();
            self.grow(holder, path)?;
        }
        Ok(Removal::Done(removed))
    }

    fn reclaim_if_empty(&mut self, id: NodeId, mut path: Path) -> Result<()> {
        let NodeId::Block(vcn) = id else { return Ok(()) };
        if !self.node(id)?.entries.is_empty() || self.node(id)?.has_children() {
            return Ok(());
        }
        self.free_block(vcn);
        let (parent, position) = path.pop().expect("block has a parent");
        let depth = path.len();
        let parent_node = self.node_mut(parent)?;
        if position < parent_node.entries.len() {
            let mut orphan = parent_node.entries.remove(position);
            orphan.child = None;
            self.mark(parent, depth);
            self.insert_from(orphan, Some(parent))
        } else if let Some(mut orphan) = parent_node.entries.pop() {
            parent_node.end_child = orphan.child;
            orphan.child = None;
            self.mark(parent, depth);
            self.insert_from(orphan, Some(parent))
        } else {
            match parent {
                NodeId::Root => {
                    self.root.end_child = None;
                    self.mark(NodeId::Root, 0);
                    Ok(())
                }
                NodeId::Block(_) => {
                    self.node_mut(parent)?.end_child = None;
                    self.reclaim_if_empty(parent, path)
                }
            }
        }
    }

    fn free_block(&mut self, vcn: u64) {
        self.blocks.remove(&vcn);
        self.changed.remove(&vcn);
        self.fresh.remove(&vcn);
        self.freed.insert(vcn);
    }

    pub fn flush(mut self) -> Result<()> {
        if self.fresh.is_empty() && self.changed.is_empty() && !self.root_changed && !self.allocation_changed && self.freed.is_empty() {
            return Ok(());
        }
        for &(offset, length) in &self.reached {
            self.volume.disk.depend_on(offset, length);
        }
        for vcn in self.fresh.clone() {
            self.write_block(vcn)?;
        }
        if !self.fresh.is_empty() {
            self.volume.barrier();
        }
        let existing: Vec<u64> = self.changed.keys().copied().filter(|v| !self.fresh.contains(v)).collect();
        let root_home = self.home(AttributeType::INDEX_ROOT)?.ok_or(Error::NotADirectory)?;
        let separate = self.touched.iter().any(|&h| h != root_home);
        if self.allocation_changed && (!existing.is_empty() || separate) {
            for &h in &self.touched {
                let mut early = self.homes[h].clone();
                if h == root_home {
                    let slot = early.slot(AttributeType::INDEX_ROOT, &self.name)?.ok_or(Error::NotADirectory)?;
                    let original = resident_attribute(AttributeType::INDEX_ROOT, &self.name, &self.original_root, false);
                    if early.replace_attribute(&slot, original).is_err() {
                        continue;
                    }
                }
                self.volume.write_record(&early)?;
            }
            self.volume.barrier();
        }
        let record_pending = self.root_changed || self.allocation_changed;
        for id in self.write_order(&existing) {
            match id {
                NodeId::Block(vcn) => self.write_block(vcn)?,
                NodeId::Root => {
                    self.store_root()?;
                    self.write_touched()?;
                }
            }
            self.volume.barrier();
        }
        if record_pending && !self.root_changed {
            self.store_root()?;
            self.write_touched()?;
            self.volume.barrier();
        }
        for &vcn in &self.freed {
            let bit = vcn * self.vcn_size / self.block_size as u64;
            self.volume.defer_free(DeferredFree::IndexBlock { directory: self.directory, name: self.name.clone(), bit });
        }
        Ok(())
    }

    fn write_order(&self, existing: &[u64]) -> Vec<NodeId> {
        let mut pending: BTreeSet<NodeId> = existing.iter().map(|&v| NodeId::Block(v)).collect();
        if self.root_changed {
            pending.insert(NodeId::Root);
        }
        let depth = |id: &NodeId| match id {
            NodeId::Root => 0,
            NodeId::Block(vcn) => self.changed.get(vcn).copied().unwrap_or(0),
        };
        let mut order = Vec::new();
        while !pending.is_empty() {
            let blocked: BTreeSet<NodeId> = self.moves.iter().filter(|(from, to)| from != to && pending.contains(from) && pending.contains(to)).map(|(_, to)| *to).collect();
            let next = pending.iter().filter(|id| !blocked.contains(id)).max_by_key(|id| depth(id)).or_else(|| pending.iter().max_by_key(|id| depth(id))).copied().unwrap();
            pending.remove(&next);
            order.push(next);
        }
        order
    }

    fn descend(&mut self, key: &[u8]) -> Result<(Path, bool)> {
        let target = name_of(key)?;
        let volume = self.volume;
        let mut path = Vec::new();
        let mut id = NodeId::Root;
        for _ in 0..32 {
            let node = self.node(id)?;
            let mut position = node.entries.len();
            for (i, entry) in node.entries.iter().enumerate() {
                match volume.upcase.collate(&target, &name_of(&entry.key)?) {
                    Ordering::Less => {
                        position = i;
                        break;
                    }
                    Ordering::Equal => {
                        path.push((id, i));
                        return Ok((path, true));
                    }
                    Ordering::Greater => {}
                }
            }
            path.push((id, position));
            match node.child_at(position) {
                Some(vcn) => id = NodeId::Block(vcn),
                None => return Ok((path, false)),
            }
        }
        corrupt("index deeper than 32 levels")
    }

    fn collect(&mut self, id: NodeId, depth: usize, out: &mut Vec<NodeEntry>) -> Result<()> {
        if depth > 32 {
            return corrupt("index deeper than 32 levels");
        }
        let node = self.node(id)?.clone();
        for position in 0..=node.entries.len() {
            if let Some(child) = node.child_at(position) {
                self.collect(NodeId::Block(child), depth + 1, out)?;
            }
            if let Some(entry) = node.entries.get(position) {
                out.push(entry.clone());
            }
        }
        Ok(())
    }

    fn entry_at(&mut self, at: &(NodeId, usize)) -> Result<&NodeEntry> {
        Ok(&self.node(at.0)?.entries[at.1])
    }

    fn grow(&mut self, id: NodeId, path: Path) -> Result<()> {
        match id {
            NodeId::Block(vcn) => {
                if self.blocks[&vcn].entries_len() > Node::block_capacity(self.block_size) {
                    self.split(vcn, path)?;
                }
                Ok(())
            }
            NodeId::Root => {
                if self.root_fits()? {
                    return Ok(());
                }
                let moved = std::mem::replace(&mut self.root, Node { entries: Vec::new(), end_child: Some(0) });
                self.root_changed = true;
                self.store_root()?;
                let vcn = self.allocate_block()?;
                self.root.end_child = Some(vcn);
                self.blocks.insert(vcn, moved);
                self.mark(NodeId::Block(vcn), 1);
                if self.blocks[&vcn].entries_len() > Node::block_capacity(self.block_size) {
                    self.split(vcn, vec![(NodeId::Root, 0)])?;
                }
                if !self.root_fits()? {
                    return Err(Error::NoSpace(format!("record {}: index root does not fit", self.directory)));
                }
                Ok(())
            }
        }
    }

    fn split(&mut self, vcn: u64, mut path: Path) -> Result<()> {
        let node = self.blocks.remove(&vcn).unwrap();
        let half = node.entries_len() / 2;
        let mut running = 0;
        let mut middle = 0;
        for (i, entry) in node.entries.iter().enumerate() {
            running += node_entry_len(entry);
            if running >= half {
                middle = i;
                break;
            }
        }
        middle = middle.clamp(1.min(node.entries.len() - 1), node.entries.len() - 1);
        let mut median = node.entries[middle].clone();
        let left = Node { entries: node.entries[..middle].to_vec(), end_child: median.child };
        let right = Node { entries: node.entries[middle + 1..].to_vec(), end_child: node.end_child };
        let depth = path.len();
        self.blocks.insert(vcn, left);
        let new_vcn = self.allocate_block()?;
        self.blocks.insert(new_vcn, right);
        self.mark(NodeId::Block(vcn), depth);
        self.mark(NodeId::Block(new_vcn), depth);
        median.child = Some(vcn);
        let (parent, position) = path.pop().unwrap();
        self.moves.push((NodeId::Block(vcn), parent));
        let parent_node = self.node_mut(parent)?;
        parent_node.set_child_at(position, new_vcn);
        parent_node.entries.insert(position, median);
        self.mark(parent, path.len());
        self.grow(parent, path)
    }

    fn root_fits(&mut self) -> Result<bool> {
        let home = self.home(AttributeType::INDEX_ROOT)?.ok_or(Error::NotADirectory)?;
        let mut probe = self.homes[home].clone();
        let slot = probe.slot(AttributeType::INDEX_ROOT, &self.name)?.ok_or(Error::NotADirectory)?;
        let value = self.root.encode_root(&self.root_header);
        let fits = probe.replace_attribute(&slot, resident_attribute(AttributeType::INDEX_ROOT, &self.name, &value, false)).is_ok();
        Ok(fits && (self.root.entries.is_empty() || probe.free_bytes() >= ROOT_SLACK))
    }

    fn store_root(&mut self) -> Result<()> {
        let value = self.root.encode_root(&self.root_header);
        self.store_attribute(resident_attribute(AttributeType::INDEX_ROOT, &self.name, &value, false))
    }

    fn home(&self, kind: AttributeType) -> Result<Option<usize>> {
        let mut found = None;
        for (index, record) in self.homes.iter().enumerate() {
            if record.slot(kind, &self.name)?.is_some() {
                if found.is_some() {
                    return Err(Error::Unsupported(format!("directory record {} splits {} across records", self.directory, kind.label())));
                }
                found = Some(index);
            }
        }
        Ok(found)
    }

    fn write_touched(&self) -> Result<()> {
        for &h in &self.touched {
            self.volume.write_record(&self.homes[h])?;
        }
        Ok(())
    }

    fn mark(&mut self, id: NodeId, depth: usize) {
        match id {
            NodeId::Root => self.root_changed = true,
            NodeId::Block(vcn) => {
                self.changed.insert(vcn, depth);
            }
        }
    }

    fn node(&mut self, id: NodeId) -> Result<&Node> {
        match id {
            NodeId::Root => Ok(&self.root),
            NodeId::Block(vcn) => {
                if !self.blocks.contains_key(&vcn) {
                    let node = self.read_block(vcn)?;
                    self.blocks.insert(vcn, node);
                }
                Ok(&self.blocks[&vcn])
            }
        }
    }

    fn node_mut(&mut self, id: NodeId) -> Result<&mut Node> {
        self.node(id)?;
        Ok(match id {
            NodeId::Root => &mut self.root,
            NodeId::Block(vcn) => self.blocks.get_mut(&vcn).unwrap(),
        })
    }

    fn allocation(&self) -> Result<Option<crate::data::StreamLayout>> {
        let inode = crate::volume::Inode { base: self.homes[0].clone(), extensions: self.homes[1..].to_vec() };
        match inode.stream(AttributeType::INDEX_ALLOCATION, &self.name)? {
            Some(Stream::NonResident(layout)) => Ok(Some(layout)),
            Some(Stream::Resident(_)) => corrupt("resident $INDEX_ALLOCATION"),
            None => Ok(None),
        }
    }

    fn read_block(&mut self, vcn: u64) -> Result<Node> {
        let layout = self.allocation()?.ok_or_else(|| Error::Corrupt("index child without $INDEX_ALLOCATION".into()))?;
        let mut block = vec![0u8; self.block_size];
        let read = Stream::NonResident(layout).read(&self.volume.disk, self.volume.cluster_size(), vcn * self.vcn_size, &mut block)?;
        if read != block.len() {
            return corrupt(format!("index block vcn {vcn} past end of allocation"));
        }
        apply_fixups(&mut block, b"INDX")?;
        self.reached.extend(layout_extents(&self.allocation()?, self.volume.cluster_size(), vcn * self.vcn_size, self.block_size as u64)?);
        if le64(&block, 0x10)? != vcn {
            return corrupt(format!("index block at vcn {vcn} claims another vcn"));
        }
        Node::parse(&block, 0x18)
    }

    fn write_block(&self, vcn: u64) -> Result<()> {
        let layout = self.allocation()?.ok_or_else(|| Error::Corrupt("index block without $INDEX_ALLOCATION".into()))?;
        let bytes = self.blocks[&vcn].encode_block(vcn, self.block_size)?;
        layout.write_plain(&self.volume.disk, self.volume.cluster_size(), vcn * self.vcn_size, &bytes)
    }

    fn bitmap(&self) -> Result<Vec<u8>> {
        match self.home(AttributeType::BITMAP)? {
            Some(h) => {
                let slot = self.homes[h].slot(AttributeType::BITMAP, &self.name)?.ok_or(Error::NotFound)?;
                attribute_value(&self.homes[h], slot.offset)
            }
            None => Ok(Vec::new()),
        }
    }

    fn allocate_block(&mut self) -> Result<u64> {
        let layout = self.allocation()?;
        let mut bitmap = self.bitmap()?;
        let blocks_allocated = layout.as_ref().map_or(0, |l| l.data_size / self.block_size as u64);
        let free = (0..blocks_allocated).find(|&i| bitmap.get((i / 8) as usize).is_some_and(|b| b & (1 << (i % 8)) == 0));
        let (index, blocks) = match free {
            Some(index) => (index, blocks_allocated),
            None => {
                let grown = self.extend_allocation(layout, blocks_allocated)?;
                (blocks_allocated, blocks_allocated + grown)
            }
        };
        let covering = (blocks.div_ceil(64) * 8) as usize;
        if bitmap.len() < covering {
            bitmap.resize(covering, 0);
        }
        bitmap[(index / 8) as usize] |= 1 << (index % 8);
        self.store_attribute(resident_attribute(AttributeType::BITMAP, &self.name, &bitmap, false))?;
        self.allocation_changed = true;
        let vcn = index * self.block_size as u64 / self.vcn_size;
        self.fresh.insert(vcn);
        Ok(vcn)
    }

    fn extend_allocation(&mut self, layout: Option<crate::data::StreamLayout>, blocks_allocated: u64) -> Result<u64> {
        let grown = blocks_allocated.clamp(1, MOST_BLOCKS_PER_GROWTH);
        let cluster = self.volume.cluster_size() as u64;
        let size = layout.as_ref().map_or(0, |l| l.data_size) + grown * self.block_size as u64;
        let have = layout.as_ref().map_or(0, |l| l.runs.iter().map(|r| r.length).sum::<u64>());
        let near = layout.as_ref().and_then(|l| l.runs.iter().rev().find_map(|r| r.lcn.map(|lcn| lcn + r.length)));
        let wanted = size.div_ceil(cluster).saturating_sub(have);
        let extents = if wanted == 0 { Vec::new() } else { self.volume.allocate_growth(wanted, near, have)? };
        let mut runs = layout.as_ref().map(|l| l.runs.clone()).unwrap_or_default();
        for extent in extents {
            let vcn = runs.last().map_or(0, |r| r.vcn + r.length);
            match runs.last_mut() {
                Some(last) if last.lcn.is_some_and(|l| l + last.length == extent.lcn) => last.length += extent.length,
                _ => runs.push(Run { vcn, lcn: Some(extent.lcn), length: extent.length }),
            }
        }
        let allocated = runs.iter().map(|r| r.length).sum::<u64>() * cluster;
        let extent = Extent { lowest_vcn: 0, runs: &runs, allocated_size: allocated, data_size: size, initialized_size: size };
        self.store_attribute(non_resident_attribute(AttributeType::INDEX_ALLOCATION, &self.name, &extent))?;
        Ok(grown)
    }

    fn store_attribute(&mut self, attribute: Vec<u8>) -> Result<()> {
        let kind = AttributeType(le32(&attribute, 0)?);
        let home = self.home(kind)?.unwrap_or(0);
        let record = &mut self.homes[home];
        match record.slot(kind, &self.name)? {
            Some(slot) => record.replace_attribute(&slot, attribute)?,
            None => {
                self.volume.insert_listed(record, attribute)?;
            }
        }
        self.touched.insert(home);
        Ok(())
    }
}

fn node_entry_len(entry: &NodeEntry) -> usize {
    (0x10 + entry.key.len()).next_multiple_of(8) + if entry.child.is_some() { 8 } else { 0 }
}

fn name_of(key: &[u8]) -> Result<Vec<u16>> {
    Ok(FileName::parse(key)?.name)
}

fn attribute_value(record: &FileRecord, offset: usize) -> Result<Vec<u8>> {
    let bytes = record.bytes();
    let length = le32(bytes, offset + 0x10)? as usize;
    let start = offset + u16::from_le_bytes([bytes[offset + 0x14], bytes[offset + 0x15]]) as usize;
    Ok(bytes[start..start + length].to_vec())
}

fn layout_extents(layout: &Option<crate::data::StreamLayout>, cluster_size: u32, offset: u64, length: u64) -> Result<Vec<(u64, u64)>> {
    match layout {
        Some(layout) => layout.disk_extents(cluster_size, offset, length),
        None => Ok(Vec::new()),
    }
}
