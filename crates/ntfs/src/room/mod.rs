use crate::Volume;
use crate::data::{Run, StreamLayout};
use crate::error::Result;
use crate::mft::{AttributeType, Extent, FileRecord, Slot, non_resident_attribute};

const SMALLEST_VALUE_WORTH_MOVING: usize = 64;

impl Volume {
    pub(crate) fn make_room(&self, record: &mut FileRecord, needed: usize) -> Result<()> {
        while record.free_bytes() < needed {
            let Some(slot) = largest_movable_stream(record)? else { return Ok(()) };
            let layout = self.stream_in_new_clusters(&resident_value(record, &slot))?;
            record.replace_attribute(&slot, non_resident_attribute(AttributeType::DATA, &slot.name, &layout.extent()))?;
        }
        Ok(())
    }

    pub(crate) fn stream_in_new_clusters(&self, value: &[u8]) -> Result<StreamLayout> {
        let cluster = self.cluster_size() as u64;
        let clusters = (value.len() as u64).div_ceil(cluster);
        let extents = if clusters == 0 { Vec::new() } else { self.allocate_clusters(clusters, None)? };
        let layout = StreamLayout {
            runs: fresh_runs(&extents),
            allocated_size: clusters * cluster,
            data_size: value.len() as u64,
            initialized_size: value.len() as u64,
            compression_unit: 0,
            compressed: false,
            encrypted: false,
        };
        if clusters > 0 {
            let mut padded = value.to_vec();
            padded.resize((clusters * cluster) as usize, 0);
            layout.write_direct(&self.disk, self.cluster_size(), 0, &padded)?;
            self.barrier();
        }
        Ok(layout)
    }
}

impl StreamLayout {
    pub(crate) fn extent(&self) -> Extent<'_> {
        Extent { lowest_vcn: 0, runs: &self.runs, allocated_size: self.allocated_size, data_size: self.data_size, initialized_size: self.initialized_size }
    }
}

fn fresh_runs(extents: &[crate::allocation::ClusterExtent]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    for extent in extents {
        let vcn = runs.last().map_or(0, |r| r.vcn + r.length);
        match runs.last_mut() {
            Some(last) if last.lcn.is_some_and(|l| l + last.length == extent.lcn) => last.length += extent.length,
            _ => runs.push(Run { vcn, lcn: Some(extent.lcn), length: extent.length }),
        }
    }
    runs
}

fn largest_movable_stream(record: &FileRecord) -> Result<Option<Slot>> {
    Ok(record
        .slots()?
        .into_iter()
        .filter(|slot| slot.kind == AttributeType::DATA && record.bytes()[slot.offset + 8] == 0)
        .filter(|slot| resident_value(record, slot).len() > SMALLEST_VALUE_WORTH_MOVING)
        .max_by_key(|slot| slot.length))
}

fn resident_value(record: &FileRecord, slot: &Slot) -> Vec<u8> {
    let bytes = &record.bytes()[slot.offset..slot.offset + slot.length];
    let offset = u16::from_le_bytes([bytes[0x14], bytes[0x15]]) as usize;
    let length = u32::from_le_bytes(bytes[0x10..0x14].try_into().unwrap()) as usize;
    bytes[offset..offset + length].to_vec()
}
