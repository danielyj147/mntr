use crate::Volume;
use crate::allocation::ClusterExtent;
use crate::data::{Run, StreamLayout};
use crate::error::{Error, Result};
use crate::mft::{Attribute, AttributeType, Extent, FileRecord, non_resident_attribute, resident_attribute};

const LARGEST_LIST_BYTES: usize = 256 * 1024;

impl Volume {
    pub(crate) fn list_value(&self, base: &FileRecord) -> Result<Option<Vec<u8>>> {
        let Some(slot) = base.slot(AttributeType::ATTRIBUTE_LIST, &[])? else {
            return Ok(None);
        };
        let attribute = Attribute::parse(&base.bytes()[slot.offset..slot.offset + slot.length])?;
        if attribute.is_resident() {
            return Ok(Some(attribute.resident_value()?.to_vec()));
        }
        let layout = list_layout(&attribute)?;
        Ok(Some(crate::data::Stream::NonResident(layout).read_all(&self.disk, self.cluster_size())?))
    }

    pub(crate) fn store_list(&self, base: &mut FileRecord, value: &[u8]) -> Result<()> {
        if value.len() > LARGEST_LIST_BYTES {
            return Err(Error::TooLarge(format!("record {}: the attribute list would grow to {} bytes, past the NTFS limit of {LARGEST_LIST_BYTES}", base.number, value.len())));
        }
        let slot = base.slot(AttributeType::ATTRIBUTE_LIST, &[])?;
        let previous = match &slot {
            Some(slot) => {
                let attribute = Attribute::parse(&base.bytes()[slot.offset..slot.offset + slot.length])?;
                (!attribute.is_resident()).then(|| list_layout(&attribute)).transpose()?
            }
            None => None,
        };
        if previous.is_none() {
            let mut attempt = base.clone();
            let resident = resident_attribute(AttributeType::ATTRIBUTE_LIST, &[], value, false);
            let stored = match &slot {
                Some(slot) => attempt.replace_attribute(slot, resident),
                None => attempt.insert_attribute(&self.upcase, resident).map(|_| ()),
            };
            match stored {
                Ok(()) => {
                    *base = attempt;
                    return Ok(());
                }
                Err(Error::NoSpace(_)) => {}
                Err(e) => return Err(e),
            }
        }
        let attribute = self.write_list_clusters(value)?;
        match &slot {
            Some(slot) => base.replace_attribute(slot, attribute),
            None => base.insert_attribute(&self.upcase, attribute).map(|_| ()),
        }
        .map_err(|e| match e {
            Error::NoSpace(why) => Error::TooLarge(format!("record {}: the attribute list no longer fits: {why}", base.number)),
            other => other,
        })?;
        if let Some(previous) = previous {
            let extents: Vec<ClusterExtent> = previous.runs.iter().filter_map(|r| r.lcn.map(|lcn| ClusterExtent { lcn, length: r.length })).collect();
            self.free_clusters(&extents)?;
        }
        Ok(())
    }

    pub(crate) fn make_room_by_moving_list(&self, base: &mut FileRecord, value: &[u8]) -> Result<bool> {
        let slot = base.slot(AttributeType::ATTRIBUTE_LIST, &[])?.ok_or(Error::NotFound)?;
        if base.bytes()[slot.offset + 8] != 0 {
            return Ok(false);
        }
        let attribute = self.write_list_clusters(value)?;
        base.replace_attribute(&slot, attribute)?;
        Ok(true)
    }

    fn write_list_clusters(&self, value: &[u8]) -> Result<Vec<u8>> {
        let cluster = self.cluster_size() as u64;
        let clusters = (value.len() as u64).div_ceil(cluster);
        let extents = self.allocate_clusters(clusters, None)?;
        let mut runs: Vec<Run> = Vec::new();
        for extent in &extents {
            let vcn = runs.last().map_or(0, |r| r.vcn + r.length);
            runs.push(Run { vcn, lcn: Some(extent.lcn), length: extent.length });
        }
        let layout =
            StreamLayout { runs, allocated_size: clusters * cluster, data_size: value.len() as u64, initialized_size: value.len() as u64, compression_unit: 0, compressed: false, encrypted: false };
        let mut padded = value.to_vec();
        padded.resize((clusters * cluster) as usize, 0);
        layout.write_plain(&self.disk, self.cluster_size(), 0, &padded)?;
        self.barrier();
        Ok(non_resident_attribute(
            AttributeType::ATTRIBUTE_LIST,
            &[],
            &Extent { lowest_vcn: 0, runs: &layout.runs, allocated_size: layout.allocated_size, data_size: layout.data_size, initialized_size: layout.initialized_size },
        ))
    }
}

fn list_layout(attribute: &Attribute) -> Result<StreamLayout> {
    let extent = attribute.non_resident()?;
    Ok(StreamLayout {
        runs: extent.runs,
        allocated_size: extent.allocated_size,
        data_size: extent.data_size,
        initialized_size: extent.initialized_size,
        compression_unit: 0,
        compressed: false,
        encrypted: false,
    })
}
