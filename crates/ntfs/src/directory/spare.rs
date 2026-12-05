use crate::Volume;
use crate::data::{Run, Stream};
use crate::directory::IndexEditor;
use crate::error::{Error, Result};
use crate::mft::{AttributeType, FileRecord, resident_attribute};

const SPARE_BLOCKS: u64 = 8;
const GROWTH_BLOCKS: u64 = 16;
const CROWDED_RECORD_BYTES: usize = 64;

impl<'v> IndexEditor<'v> {
    pub fn open_for_insert(volume: &'v Volume, directory: u64, name: &[u16]) -> Result<Self> {
        volume.keep_spare_index_blocks(directory, name)?;
        Self::open(volume, directory, name)
    }
}

impl Volume {
    fn keep_spare_index_blocks(&self, directory: u64, name: &[u16]) -> Result<()> {
        let inode = self.inode(directory)?;
        let Some(Stream::NonResident(layout)) = inode.stream(AttributeType::INDEX_ALLOCATION, name)? else {
            return Ok(());
        };
        let records: Vec<FileRecord> = inode.records().cloned().collect();
        let homes: Vec<&FileRecord> = records.iter().filter(|r| r.slot(AttributeType::INDEX_ALLOCATION, name).ok().flatten().is_some()).collect();
        let crowded = matches!(homes[..], [home] if home.free_bytes() < CROWDED_RECORD_BYTES);
        if homes.len() < 2 && !crowded {
            return Ok(());
        }
        let block = self.boot.index_block_size as u64;
        let blocks = layout.data_size / block;
        let bitmap = match inode.stream(AttributeType::BITMAP, name)? {
            Some(Stream::Resident(bits)) => bits,
            Some(Stream::NonResident(_)) => return Err(Error::Unsupported(format!("directory record {directory} has a non-resident index bitmap"))),
            None => Vec::new(),
        };
        let used = |i: u64| bitmap.get((i / 8) as usize).is_some_and(|b| b & (1 << (i % 8)) != 0);
        if (0..blocks).filter(|&i| !used(i)).count() as u64 >= SPARE_BLOCKS {
            return Ok(());
        }
        let cluster = self.cluster_size() as u64;
        let size = layout.data_size + GROWTH_BLOCKS * block;
        let have = layout.cluster_count();
        let near = layout.runs.iter().rev().find_map(|r| r.lcn.map(|l| l + r.length));
        let wanted = size.div_ceil(cluster).saturating_sub(have);
        let mut runs = layout.runs.clone();
        for extent in self.allocate_growth(wanted, near, have)? {
            let vcn = runs.last().map_or(0, |r| r.vcn + r.length);
            match runs.last_mut() {
                Some(last) if last.lcn.is_some_and(|l| l + last.length == extent.lcn) => last.length += extent.length,
                _ => runs.push(Run { vcn, lcn: Some(extent.lcn), length: extent.length }),
            }
        }
        let allocated = runs.iter().map(|r| r.length).sum::<u64>() * cluster;
        let grown = crate::data::StreamLayout { runs, allocated_size: allocated, data_size: size, initialized_size: size, ..layout };
        self.barrier();
        self.store_stream(records, AttributeType::INDEX_ALLOCATION, name, &grown)?;
        self.barrier();
        self.cover_index_bitmap(directory, name, size / block, bitmap)
    }

    fn cover_index_bitmap(&self, directory: u64, name: &[u16], blocks: u64, mut bitmap: Vec<u8>) -> Result<()> {
        let covering = (blocks.div_ceil(64) * 8) as usize;
        if bitmap.len() >= covering {
            return Ok(());
        }
        bitmap.resize(covering, 0);
        let inode = self.inode(directory)?;
        let mut home = inode.records().find(|r| r.slot(AttributeType::BITMAP, name).ok().flatten().is_some()).cloned().ok_or(Error::NotFound)?;
        let slot = home.slot(AttributeType::BITMAP, name)?.ok_or(Error::NotFound)?;
        home.replace_attribute(&slot, resident_attribute(AttributeType::BITMAP, name, &bitmap, false))?;
        self.write_record(&home)?;
        self.barrier();
        Ok(())
    }
}
