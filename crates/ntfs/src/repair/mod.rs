use std::collections::BTreeSet;

use crate::Volume;
use crate::allocation::{BitmapFile, ClusterExtent};
use crate::check::{Finding, Repair};
use crate::directory::{FileName, IndexEditor, NodeEntry};
use crate::error::{Error, Result};
use crate::files::I30;
use crate::mft::{AttributeType, FileReference, well_known};

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Repaired {
    pub applied: usize,
    pub skipped: Vec<String>,
}

impl Volume {
    pub fn repair<'f>(&self, findings: impl IntoIterator<Item = &'f Finding>) -> Result<Repaired> {
        let planned: BTreeSet<Ordered> = findings.into_iter().filter_map(|f| f.repair.clone()).map(Ordered).collect();
        let outcome = self.transaction(|volume| {
            let mut outcome = Repaired::default();
            for Ordered(repair) in &planned {
                match volume.apply_repair(repair) {
                    Ok(()) => outcome.applied += 1,
                    Err(Error::Unsupported(reason)) => outcome.skipped.push(reason),
                    Err(e) => return Err(e),
                }
                volume.barrier();
            }
            Ok(outcome)
        })?;
        self.sync()?;
        Ok(outcome)
    }

    fn apply_repair(&self, repair: &Repair) -> Result<()> {
        match repair {
            Repair::DropName { record, parent, name } => self.drop_name(*record, *parent, name),
            Repair::Orphan { record } => self.recover_orphan(*record),
            Repair::SyncDuplicated { record } => self.resync_names(*record),
            Repair::SyncMirror { record } => self.write_record(&self.record(*record)?),
            Repair::ClearRecordBit { record } => BitmapFile::new(self, well_known::MFT, AttributeType::BITMAP, &[]).set_range(*record, 1, false),
            Repair::ReleaseIndexBlock { directory, bit } => BitmapFile::new(self, *directory, AttributeType::BITMAP, &I30).set_range(*bit, 1, false),
            Repair::ReleaseExtension { record, clusters } => self.release_extension(*record, clusters),
            Repair::RaiseAllocated { record, kind, name } => self.raise_allocated(*record, AttributeType(*kind), name),
            Repair::FreeClusters { lcn, length } => self.free_clusters(&[ClusterExtent { lcn: *lcn, length: *length }]),
        }
    }

    fn release_extension(&self, number: u64, clusters: &[(u64, u64)]) -> Result<()> {
        let mut extension = self.record(number)?;
        if !extension.in_use() || !extension.is_extension() {
            return Ok(());
        }
        self.release_record(&mut extension)?;
        self.free_clusters(&clusters.iter().map(|&(lcn, length)| ClusterExtent { lcn, length }).collect::<Vec<_>>())
    }

    fn raise_allocated(&self, number: u64, kind: AttributeType, name: &[u16]) -> Result<()> {
        let inode = self.inode(number)?;
        let Some(crate::data::Stream::NonResident(layout)) = inode.stream(kind, name)? else {
            return Err(Error::Unsupported(format!("record {number} {} is not a non-resident stream", kind.label())));
        };
        if layout.compressed || layout.encrypted {
            return Err(Error::Unsupported(format!("raising the allocated size of compressed or encrypted record {number}")));
        }
        let first_piece = |record: &crate::mft::FileRecord, slot: &crate::mft::Slot| {
            crate::mft::Attribute::parse(&record.bytes()[slot.offset..slot.offset + slot.length]).and_then(|a| a.non_resident()).ok().filter(|n| n.lowest_vcn == 0)
        };
        let (mut owner, slot, first) = inode
            .records()
            .find_map(|record| {
                let slot = record.slots().ok()?.into_iter().find(|s| s.kind == kind && s.name == name && first_piece(record, s).is_some())?;
                let first = first_piece(record, &slot)?;
                Some((record.clone(), slot, first))
            })
            .ok_or(Error::NotFound)?;
        let allocated = layout.cluster_count() * self.cluster_size() as u64;
        let extent = crate::mft::Extent { lowest_vcn: 0, runs: &first.runs, allocated_size: allocated, data_size: first.data_size, initialized_size: first.initialized_size };
        owner.replace_attribute(&slot, crate::mft::non_resident_attribute(kind, name, &extent))?;
        self.write_record(&owner)?;
        if kind == AttributeType::DATA && name.is_empty() {
            self.resync_names(number)?;
        }
        Ok(())
    }

    fn drop_name(&self, number: u64, parent: u64, name: &[u16]) -> Result<()> {
        let mut record = self.record(number)?;
        let mut remaining = 0u16;
        let mut target = None;
        for slot in record.slots()?.into_iter().filter(|s| s.kind == AttributeType::FILE_NAME) {
            let bytes = &record.bytes()[slot.offset..slot.offset + slot.length];
            let value_offset = u16::from_le_bytes([bytes[0x14], bytes[0x15]]) as usize;
            let parsed = FileName::parse(&bytes[value_offset..])?;
            if target.is_none() && parsed.parent.record() == parent && parsed.name == name {
                target = Some(slot);
            } else {
                remaining += 1;
            }
        }
        let slot = target.ok_or(Error::NotFound)?;
        self.remove_listed(&mut record, &slot)?;
        record.set_link_count(remaining);
        self.write_record(&record)
    }

    fn recover_orphan(&self, number: u64) -> Result<()> {
        let inode = self.inode(number)?;
        let reference = inode.base.reference();
        let mut relinked = true;
        for attribute in inode.find(AttributeType::FILE_NAME, &[])? {
            let key = attribute.resident_value()?.to_vec();
            let parent = FileName::parse(&key)?.parent;
            if !self.relinkable(parent)? {
                relinked = false;
                continue;
            }
            let mut editor = IndexEditor::open_for_insert(self, parent.record(), &I30)?;
            match editor.insert(NodeEntry::leaf(reference.0, key)) {
                Ok(()) => editor.flush()?,
                Err(Error::Exists) => relinked = false,
                Err(e) => return Err(e),
            }
        }
        if relinked {
            return Ok(());
        }
        if inode.is_directory() && !self.list(&inode)?.is_empty() {
            return Err(Error::Unsupported(format!("orphan directory record {number} cannot be relinked and still has entries")));
        }
        self.discard(inode)
    }

    fn relinkable(&self, parent: FileReference) -> Result<bool> {
        Ok(match self.inode_by_reference(parent) {
            Ok(directory) => directory.is_directory() && directory.base.in_use(),
            Err(_) => false,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Ordered(Repair);

impl Ordered {
    fn rank(&self) -> u8 {
        match self.0 {
            Repair::DropName { .. } => 0,
            Repair::Orphan { .. } => 1,
            Repair::SyncDuplicated { .. } => 2,
            Repair::SyncMirror { .. } => 2,
            Repair::ReleaseIndexBlock { .. } => 3,
            Repair::ClearRecordBit { .. } => 4,
            Repair::ReleaseExtension { .. } => 4,
            Repair::RaiseAllocated { .. } => 1,
            Repair::FreeClusters { .. } => 5,
        }
    }

    fn key(&self) -> (u8, u64, u64) {
        match &self.0 {
            Repair::DropName { record, parent, .. } => (self.rank(), *record, *parent),
            Repair::Orphan { record } | Repair::SyncDuplicated { record } | Repair::SyncMirror { record } | Repair::ClearRecordBit { record } => (self.rank(), *record, 0),
            Repair::ReleaseIndexBlock { directory, bit } => (self.rank(), *directory, *bit),
            Repair::ReleaseExtension { record, .. } => (self.rank(), *record, 0),
            Repair::RaiseAllocated { record, kind, .. } => (self.rank(), *record, *kind as u64),
            Repair::FreeClusters { lcn, length } => (self.rank(), *lcn, *length),
        }
    }
}

impl PartialOrd for Ordered {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ordered {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.key().cmp(&other.key()).then_with(|| format!("{:?}", self.0).cmp(&format!("{:?}", other.0)))
    }
}
