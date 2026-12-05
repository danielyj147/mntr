use crate::Volume;
use crate::data::{Run, Stream, StreamLayout};
use crate::error::{Error, Result, corrupt};
use crate::mft::{AttributeType, Extent, FileRecord, non_resident_attribute, well_known};

const RECORDS_PER_GROWTH: u64 = 64;

impl Volume {
    pub(crate) fn grow_mft(&self) -> Result<()> {
        let mut record = self.record(well_known::MFT)?;
        if record.slot(AttributeType::ATTRIBUTE_LIST, &[])?.is_some() {
            return Err(Error::Unsupported("growing an $MFT that uses an attribute list".into()));
        }
        let inode = self.inode(well_known::MFT)?;
        let Some(Stream::NonResident(data)) = inode.stream(AttributeType::DATA, &[])? else {
            return corrupt("$MFT data is not non-resident");
        };
        let Some(Stream::NonResident(bitmap)) = inode.stream(AttributeType::BITMAP, &[])? else {
            return Err(Error::Unsupported("$MFT bitmap is resident".into()));
        };
        let cluster = self.cluster_size() as u64;
        let record_size = self.record_size();
        let grow_bytes = (RECORDS_PER_GROWTH * record_size).next_multiple_of(cluster);
        let near = data.runs.iter().rev().find_map(|r| r.lcn.map(|l| l + r.length)).unwrap_or(self.boot.mft_lcn);
        let extents = self.allocate_mft_clusters(grow_bytes / cluster, near)?;
        let old_records = data.data_size / record_size;
        let new_records = (data.data_size + grow_bytes) / record_size;
        self.barrier();

        let mut runs = data.runs.clone();
        append(&mut runs, extents.iter().map(|e| (e.lcn, e.length)));
        let grown = StreamLayout { runs: runs.clone(), ..data.clone() };
        for number in old_records..new_records {
            let blank = FileRecord::blank(number, record_size as usize, 1).to_disk()?;
            grown.write_plain(&self.disk, self.cluster_size(), number * record_size, &blank)?;
        }
        let bitmap_bytes_needed = new_records.div_ceil(64) * 8;
        let mut bitmap_layout = bitmap.clone();
        if bitmap_bytes_needed > bitmap.data_size {
            if bitmap_bytes_needed > bitmap.allocated_size {
                let more = (bitmap_bytes_needed - bitmap.allocated_size).div_ceil(cluster);
                let near = bitmap.runs.iter().rev().find_map(|r| r.lcn.map(|l| l + r.length));
                let extents = self.allocate_clusters(more, near)?;
                append(&mut bitmap_layout.runs, extents.iter().map(|e| (e.lcn, e.length)));
                bitmap_layout.allocated_size = bitmap_layout.runs.iter().map(|r| r.length).sum::<u64>() * cluster;
            }
            let zeros = vec![0u8; (bitmap_bytes_needed - bitmap.initialized_size) as usize];
            bitmap_layout.write_plain(&self.disk, self.cluster_size(), bitmap.initialized_size, &zeros)?;
            bitmap_layout.data_size = bitmap_bytes_needed;
            bitmap_layout.initialized_size = bitmap_bytes_needed;
        }
        self.barrier();

        let data_extent = Extent {
            lowest_vcn: 0,
            runs: &runs,
            allocated_size: runs.iter().map(|r| r.length).sum::<u64>() * cluster,
            data_size: new_records * record_size,
            initialized_size: new_records * record_size,
        };
        let slot = record.slot(AttributeType::DATA, &[])?.ok_or(Error::NotFound)?;
        record.replace_attribute(&slot, non_resident_attribute(AttributeType::DATA, &[], &data_extent))?;
        let bitmap_extent =
            Extent { lowest_vcn: 0, runs: &bitmap_layout.runs, allocated_size: bitmap_layout.allocated_size, data_size: bitmap_layout.data_size, initialized_size: bitmap_layout.initialized_size };
        let slot = record.slot(AttributeType::BITMAP, &[])?.ok_or(Error::NotFound)?;
        record.replace_attribute(&slot, non_resident_attribute(AttributeType::BITMAP, &[], &bitmap_extent))?;
        self.write_record(&record)?;
        self.barrier();
        self.reload_mft()
    }
}

fn append(runs: &mut Vec<Run>, extents: impl Iterator<Item = (u64, u64)>) {
    for (lcn, length) in extents {
        let vcn = runs.last().map_or(0, |r| r.vcn + r.length);
        match runs.last_mut() {
            Some(last) if last.lcn.is_some_and(|l| l + last.length == lcn) => last.length += length,
            _ => runs.push(Run { vcn, lcn: Some(lcn), length }),
        }
    }
}
