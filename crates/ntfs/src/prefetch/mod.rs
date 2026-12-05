use crate::Volume;
use crate::data::Stream;
use crate::error::Result;
use crate::files::I30;
use crate::mft::AttributeType;
use crate::volume::Inode;

const MERGE_GAP: u64 = 256 * 1024;
const LONGEST_SPAN: u64 = 8 << 20;
const LARGEST_PREFETCHED_INDEX: u64 = 32 << 20;

impl Volume {
    pub fn prefetch_records(&self, numbers: impl IntoIterator<Item = u64>) -> Result<()> {
        let mut extents: Vec<(u64, u64)> = Vec::new();
        for number in numbers {
            extents.extend(self.record_extents(number)?);
        }
        self.prefetch_extents(extents)
    }

    pub fn prefetch_index(&self, directory: &Inode) -> Result<()> {
        match directory.stream(AttributeType::INDEX_ALLOCATION, &I30)? {
            Some(Stream::NonResident(layout)) if layout.data_size <= LARGEST_PREFETCHED_INDEX => self.prefetch_extents(layout.disk_extents(self.cluster_size(), 0, layout.data_size)?),
            _ => Ok(()),
        }
    }

    fn prefetch_extents(&self, extents: Vec<(u64, u64)>) -> Result<()> {
        for (start, stop) in spans(extents, MERGE_GAP, LONGEST_SPAN) {
            self.disk.prefetch(start, stop - start)?;
        }
        Ok(())
    }
}

pub fn spans(mut extents: Vec<(u64, u64)>, gap: u64, longest: u64) -> Vec<(u64, u64)> {
    extents.sort_unstable();
    let mut spans: Vec<(u64, u64)> = Vec::new();
    for (offset, length) in extents {
        let end = offset + length;
        match spans.last_mut() {
            Some((start, stop)) if offset <= *stop + gap && end - *start <= longest => *stop = (*stop).max(end),
            _ => spans.push((offset, end)),
        }
    }
    spans
}
