use crate::Volume;
use crate::allocation::ClusterExtent;
use crate::data::{Run, Stream, StreamLayout};
use crate::error::{Error, Result};
use crate::mft::{AttributeType, FileRecord, FileReference, non_resident_attribute, resident_attribute};
use crate::volume::Inode;

const ZERO_CHUNK: usize = 1024 * 1024;

struct Owned {
    records: Vec<FileRecord>,
    home: usize,
}

impl Volume {
    pub fn write(&self, file: FileReference, offset: u64, data: &[u8]) -> Result<()> {
        self.write_data(file, &[], offset, data)?;
        self.touch(file.record(), true)
    }

    pub fn truncate(&self, file: FileReference, size: u64) -> Result<()> {
        self.truncate_data(file, &[], size)?;
        self.touch(file.record(), true)
    }

    pub fn write_stream(&self, file: FileReference, name: &[u16], offset: u64, data: &[u8]) -> Result<()> {
        match name.is_empty() {
            true => self.write(file, offset, data),
            false => {
                self.write_data(file, name, offset, data)?;
                self.refresh_names(file.record())
            }
        }
    }

    pub fn truncate_stream(&self, file: FileReference, name: &[u16], size: u64) -> Result<()> {
        match name.is_empty() {
            true => self.truncate(file, size),
            false => self.truncate_data(file, name, size),
        }
    }

    pub fn remove_stream(&self, file: FileReference, name: &[u16]) -> Result<()> {
        self.require_transaction()?;
        if name.is_empty() {
            return Err(Error::InvalidName("the unnamed data stream cannot be removed".into()));
        }
        let inode = self.writable_stream(file, name)?;
        let released = match inode.stream(AttributeType::DATA, name)? {
            Some(Stream::NonResident(layout)) => split_runs(&layout.runs, 0).1,
            Some(Stream::Resident(_)) => Vec::new(),
            None => return Err(Error::NotFound),
        };
        self.drop_stream(inode, AttributeType::DATA, name)?;
        self.barrier();
        self.free_clusters(&released)
    }

    fn write_data(&self, file: FileReference, name: &[u16], offset: u64, data: &[u8]) -> Result<()> {
        self.require_transaction()?;
        let inode = self.writable_stream(file, name)?;
        let end = offset.checked_add(data.len() as u64).ok_or_else(|| Error::NoSpace("write beyond 2^64".into()))?;
        let (mut owned, stream) = self.data_stream(inode, name)?;
        match stream {
            Stream::Resident(mut value) if end <= self.record_size() => {
                if value.len() < end as usize {
                    value.resize(end as usize, 0);
                }
                value[offset as usize..end as usize].copy_from_slice(data);
                self.store_resident_data(owned, name, value)
            }
            Stream::Resident(value) => {
                let layout = self.make_non_resident(&mut owned, name, &value)?;
                self.barrier();
                self.extend_written(owned, name, layout, offset, data)
            }
            Stream::NonResident(layout) if end <= layout.initialized_size => layout.write_direct(&self.disk, self.cluster_size(), offset, data),
            Stream::NonResident(layout) => self.extend_written(owned, name, layout, offset, data),
        }
    }

    fn truncate_data(&self, file: FileReference, name: &[u16], size: u64) -> Result<()> {
        self.require_transaction()?;
        let inode = self.writable_stream(file, name)?;
        if !inode.has(AttributeType::DATA, name)? {
            return Err(Error::NotFound);
        }
        let (mut owned, stream) = self.data_stream(inode, name)?;
        match stream {
            Stream::Resident(mut value) if size <= self.record_size() => {
                value.resize(size as usize, 0);
                self.store_resident_data(owned, name, value)
            }
            Stream::Resident(value) => {
                let layout = self.make_non_resident(&mut owned, name, &value)?;
                self.barrier();
                self.extend_size(owned, name, &layout, size)
            }
            Stream::NonResident(layout) if size >= layout.data_size => self.extend_size(owned, name, &layout, size),
            Stream::NonResident(layout) => {
                let cluster = self.cluster_size() as u64;
                let keep = size.div_ceil(cluster);
                let (kept, released) = split_runs(&layout.runs, keep);
                let shrunk = StreamLayout { runs: kept, allocated_size: keep * cluster, data_size: size, initialized_size: layout.initialized_size.min(size), ..layout };
                self.store_non_resident_data(owned, name, &shrunk)?;
                self.barrier();
                self.free_clusters(&released)
            }
        }
    }

    fn data_stream(&self, inode: Inode, name: &[u16]) -> Result<(Owned, Stream)> {
        let stream = inode.stream(AttributeType::DATA, name)?;
        let mut records = vec![inode.base];
        records.extend(inode.extensions);
        let home = records.iter().position(|r| r.slot(AttributeType::DATA, name).ok().flatten().is_some()).unwrap_or(0);
        match stream {
            Some(stream) => Ok((Owned { records, home }, stream)),
            None => {
                self.insert_listed(&mut records[0], resident_attribute(AttributeType::DATA, name, &[], false))?;
                Ok((Owned { records, home: 0 }, Stream::Resident(Vec::new())))
            }
        }
    }

    fn extend_written(&self, owned: Owned, name: &[u16], layout: StreamLayout, offset: u64, data: &[u8]) -> Result<()> {
        let end = offset + data.len() as u64;
        let mut layout = self.ensure_allocated(&layout, end)?;
        self.barrier();
        if offset > layout.initialized_size {
            self.zero_fill(&layout, layout.initialized_size, offset)?;
        }
        layout.write_direct(&self.disk, self.cluster_size(), offset, data)?;
        self.barrier();
        layout.data_size = layout.data_size.max(end);
        layout.initialized_size = layout.initialized_size.max(end);
        self.store_non_resident_data(owned, name, &layout)
    }

    fn extend_size(&self, owned: Owned, name: &[u16], layout: &StreamLayout, size: u64) -> Result<()> {
        let mut layout = self.ensure_allocated(layout, size)?;
        self.barrier();
        layout.data_size = size;
        self.store_non_resident_data(owned, name, &layout)
    }

    fn writable_stream(&self, file: FileReference, name: &[u16]) -> Result<Inode> {
        let inode = self.inode_by_reference(file)?;
        if inode.is_directory() && name.is_empty() {
            return Err(Error::IsADirectory);
        }
        let data = inode.find(AttributeType::DATA, name)?;
        if data.iter().any(|a| a.is_compressed() || a.is_encrypted() || a.is_sparse()) {
            return Err(Error::Unsupported(format!("writing compressed, sparse or encrypted record {}", inode.number())));
        }
        Ok(inode)
    }

    fn store_resident_data(&self, mut owned: Owned, name: &[u16], value: Vec<u8>) -> Result<()> {
        let record = &owned.records[owned.home];
        let slot = record.slot(AttributeType::DATA, name)?.ok_or(Error::NotFound)?;
        let mut attempt = record.clone();
        match attempt.replace_attribute(&slot, resident_attribute(AttributeType::DATA, name, &value, false)) {
            Ok(()) => self.write_record(&attempt),
            Err(Error::NoSpace(_)) => {
                self.make_non_resident(&mut owned, name, &value)?;
                self.write_record(&owned.records[owned.home])
            }
            Err(e) => Err(e),
        }
    }

    fn make_non_resident(&self, owned: &mut Owned, name: &[u16], value: &[u8]) -> Result<StreamLayout> {
        let layout = self.stream_in_new_clusters(value)?;
        let record = &mut owned.records[owned.home];
        let slot = record.slot(AttributeType::DATA, name)?.ok_or(Error::NotFound)?;
        record.replace_attribute(&slot, non_resident_attribute(AttributeType::DATA, name, &layout.extent()))?;
        Ok(layout)
    }

    fn store_non_resident_data(&self, owned: Owned, name: &[u16], layout: &StreamLayout) -> Result<()> {
        self.store_stream(owned.records, AttributeType::DATA, name, layout)
    }

    fn ensure_allocated(&self, layout: &StreamLayout, end: u64) -> Result<StreamLayout> {
        let cluster = self.cluster_size() as u64;
        let have = layout.cluster_count();
        let need = end.div_ceil(cluster);
        if need <= have {
            return Ok(layout.clone());
        }
        let near = layout.runs.iter().rev().find_map(|r| r.lcn.map(|l| l + r.length));
        let extents = self.allocate_growth(need - have, near, have)?;
        Ok(StreamLayout { runs: runs_from(&layout.runs, &extents), allocated_size: need * cluster, ..layout.clone() })
    }

    fn zero_fill(&self, layout: &StreamLayout, from: u64, to: u64) -> Result<()> {
        let zeros = vec![0u8; ZERO_CHUNK];
        let mut at = from;
        while at < to {
            let take = ((to - at) as usize).min(ZERO_CHUNK);
            layout.write_direct(&self.disk, self.cluster_size(), at, &zeros[..take])?;
            at += take as u64;
        }
        Ok(())
    }
}

fn runs_from(existing: &[Run], extents: &[ClusterExtent]) -> Vec<Run> {
    let mut runs = existing.to_vec();
    for extent in extents {
        let vcn = runs.last().map_or(0, |r| r.vcn + r.length);
        match runs.last_mut() {
            Some(last) if last.lcn.is_some_and(|l| l + last.length == extent.lcn) => last.length += extent.length,
            _ => runs.push(Run { vcn, lcn: Some(extent.lcn), length: extent.length }),
        }
    }
    runs
}

fn split_runs(runs: &[Run], keep: u64) -> (Vec<Run>, Vec<ClusterExtent>) {
    let mut kept = Vec::new();
    let mut released = Vec::new();
    for run in runs {
        if run.vcn + run.length <= keep {
            kept.push(*run);
        } else if run.vcn >= keep {
            if let Some(lcn) = run.lcn {
                released.push(ClusterExtent { lcn, length: run.length });
            }
        } else {
            let head = keep - run.vcn;
            kept.push(Run { length: head, ..*run });
            if let Some(lcn) = run.lcn {
                released.push(ClusterExtent { lcn: lcn + head, length: run.length - head });
            }
        }
    }
    (kept, released)
}
