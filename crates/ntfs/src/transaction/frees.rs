use std::collections::BTreeSet;

use crate::Volume;
use crate::allocation::{BitmapFile, ClusterExtent};
use crate::error::Result;
use crate::mft::{AttributeType, well_known};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeferredFree {
    Clusters(ClusterExtent),
    Record(u64),
    IndexBlock { directory: u64, name: Vec<u16>, bit: u64 },
}

#[derive(Default)]
pub struct Frees {
    operation: Vec<DeferredFree>,
    batch: Vec<DeferredFree>,
}

impl Frees {
    pub fn begin(&mut self) {
        self.operation.clear();
    }

    pub fn keep(&mut self) {
        self.batch.append(&mut self.operation);
    }

    pub fn drop_operation(&mut self) {
        self.operation.clear();
    }

    pub fn take_batch(&mut self) -> Vec<DeferredFree> {
        std::mem::take(&mut self.batch)
    }

    pub fn pending(&self) -> usize {
        self.batch.len()
    }
}

impl Volume {
    pub(crate) fn defer_free(&self, free: DeferredFree) {
        self.frees.lock().unwrap_or_else(|p| p.into_inner()).operation.push(free);
    }

    pub(crate) fn release_now(&self, frees: &[DeferredFree]) -> Result<()> {
        let clusters = BitmapFile::new(self, well_known::BITMAP, AttributeType::DATA, &[]);
        let records = BitmapFile::new(self, well_known::MFT, AttributeType::BITMAP, &[]);
        let released_records: BTreeSet<u64> = frees.iter().filter_map(|free| if let DeferredFree::Record(n) = free { Some(*n) } else { None }).collect();
        for free in frees {
            match free {
                DeferredFree::Clusters(extent) => {
                    clusters.set_range(extent.lcn, extent.length, false)?;
                    self.forget_largest_free();
                }
                DeferredFree::Record(number) => records.set_range(*number, 1, false)?,
                DeferredFree::IndexBlock { directory, .. } if released_records.contains(directory) => {}
                DeferredFree::IndexBlock { directory, name, bit } => BitmapFile::new(self, *directory, AttributeType::BITMAP, name).set_range(*bit, 1, false)?,
            }
        }
        Ok(())
    }
}
