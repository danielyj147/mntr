use crate::Volume;
use crate::data::Stream;
use crate::error::Result;
use crate::files::I30;
use crate::mft::{AttributeType, well_known};

const SMALL_STREAM: u64 = 64 * 1024;

pub struct RecordsInUse {
    bitmap: Vec<u8>,
    next: u64,
    slots: u64,
}

impl Iterator for RecordsInUse {
    type Item = u64;

    fn next(&mut self) -> Option<u64> {
        while self.next < self.slots {
            let number = self.next;
            self.next += 1;
            if self.bitmap[(number / 8) as usize] >> (number % 8) & 1 == 1 {
                return Some(number);
            }
        }
        None
    }
}

impl Volume {
    pub fn records_in_use(&self) -> Result<RecordsInUse> {
        let mft = self.inode(well_known::MFT)?;
        let bitmap = self.read_stream(&mft, AttributeType::BITMAP, &[])?;
        let slots = match self.mft_stream() {
            Stream::NonResident(layout) => layout.data_size / self.record_size(),
            Stream::Resident(bytes) => bytes.len() as u64 / self.record_size(),
        };
        let slots = slots.min(bitmap.len() as u64 * 8);
        Ok(RecordsInUse { bitmap, next: 0, slots })
    }

    pub fn record_extents_of(&self, numbers: &[u64]) -> Result<Vec<(u64, u64)>> {
        let mut extents = Vec::with_capacity(numbers.len());
        for &number in numbers {
            extents.extend(self.record_extents(number)?);
        }
        Ok(extents)
    }

    pub fn index_extents_if_directory(&self, number: u64) -> Result<Vec<(u64, u64)>> {
        let record = self.record(number)?;
        if !record.in_use() || !record.is_directory() || record.base().record() != 0 {
            return Ok(Vec::new());
        }
        match self.inode(number)?.stream(AttributeType::INDEX_ALLOCATION, &I30)? {
            Some(Stream::NonResident(layout)) => layout.disk_extents(self.cluster_size(), 0, layout.data_size),
            _ => Ok(Vec::new()),
        }
    }

    pub fn small_stream_extents(&self, number: u64) -> Result<Vec<(u64, u64)>> {
        let record = self.record(number)?;
        if !record.in_use() || record.base().record() != 0 {
            return Ok(Vec::new());
        }
        let inode = self.inode(number)?;
        let mut extents = Vec::new();
        for attribute in inode.attributes()? {
            if attribute.kind() != AttributeType::DATA || attribute.name_length() == 0 {
                continue;
            }
            if let Ok(layout) = attribute.non_resident()
                && layout.lowest_vcn == 0
                && layout.data_size <= SMALL_STREAM
                && let Some(Stream::NonResident(stream)) = inode.stream(AttributeType::DATA, &attribute.name_units())?
            {
                extents.extend(stream.disk_extents(self.cluster_size(), 0, stream.data_size)?);
            }
        }
        Ok(extents)
    }

    pub fn prefetch_span(&self, start: u64, stop: u64) -> Result<()> {
        Ok(self.disk.prefetch(start, stop - start)?)
    }
}
