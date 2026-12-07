use crate::data::lznt1::decompress_unit;
use crate::data::runlist::Run;
use crate::disk::Disk;
use crate::error::{Error, Result, corrupt};

#[derive(Debug, Clone)]
pub struct StreamLayout {
    pub runs: Vec<Run>,
    pub allocated_size: u64,
    pub data_size: u64,
    pub initialized_size: u64,
    pub compression_unit: u8,
    pub compressed: bool,
    pub encrypted: bool,
}

#[derive(Debug, Clone)]
pub enum Stream {
    Resident(Vec<u8>),
    NonResident(StreamLayout),
}

#[derive(Debug, Clone, Copy)]
struct Extent {
    lcn: Option<u64>,
    clusters: u64,
}

impl Stream {
    pub fn size(&self) -> u64 {
        match self {
            Stream::Resident(value) => value.len() as u64,
            Stream::NonResident(layout) => layout.data_size,
        }
    }

    pub fn read_all(&self, disk: &Disk, cluster_size: u32) -> Result<Vec<u8>> {
        if self.size() > disk.size() {
            return corrupt(format!("stream of {} bytes on a device of {} bytes", self.size(), disk.size()));
        }
        let mut buf = vec![0u8; self.size() as usize];
        let read = self.read(disk, cluster_size, 0, &mut buf)?;
        buf.truncate(read);
        Ok(buf)
    }

    pub fn read(&self, disk: &Disk, cluster_size: u32, offset: u64, buf: &mut [u8]) -> Result<usize> {
        let size = self.size();
        if offset >= size {
            return Ok(0);
        }
        let len = buf.len().min((size - offset) as usize);
        let buf = &mut buf[..len];
        match self {
            Stream::Resident(value) => {
                buf.copy_from_slice(&value[offset as usize..offset as usize + len]);
            }
            Stream::NonResident(layout) => {
                if layout.encrypted {
                    return Err(Error::Unsupported("reading EFS-encrypted data".into()));
                }
                let initialized = layout.initialized_size.min(size);
                let readable = if offset >= initialized { 0 } else { ((initialized - offset) as usize).min(len) };
                buf[readable..].fill(0);
                if readable > 0 {
                    if layout.compressed {
                        layout.read_compressed(disk, cluster_size, offset, &mut buf[..readable])?;
                    } else {
                        layout.read_plain(disk, cluster_size, offset, &mut buf[..readable])?;
                    }
                }
            }
        }
        Ok(len)
    }
}

impl StreamLayout {
    pub fn cluster_count(&self) -> u64 {
        self.runs.last().map_or(0, |r| r.vcn + r.length)
    }

    fn extents(&self, vcn: u64, clusters: u64) -> Result<Vec<Extent>> {
        let mut out = Vec::new();
        let mut next = vcn;
        let end = vcn + clusters;
        let mut index = self.runs.partition_point(|r| r.vcn + r.length <= vcn);
        while next < end {
            let Some(run) = self.runs.get(index) else {
                return corrupt(format!("vcn {next} not mapped by runlist"));
            };
            if run.vcn > next {
                return corrupt(format!("runlist gap at vcn {next}"));
            }
            let skip = next - run.vcn;
            let take = (run.length - skip).min(end - next);
            out.push(Extent { lcn: run.lcn.map(|l| l + skip), clusters: take });
            next += take;
            index += 1;
        }
        Ok(out)
    }

    fn read_plain(&self, disk: &Disk, cluster_size: u32, offset: u64, buf: &mut [u8]) -> Result<()> {
        let cs = cluster_size as u64;
        let first_vcn = offset / cs;
        let last_vcn = (offset + buf.len() as u64 - 1) / cs;
        let mut cursor = offset;
        let mut written = 0usize;
        for extent in self.extents(first_vcn, last_vcn - first_vcn + 1)? {
            let extent_start = cursor - cursor % cs;
            let within = cursor - extent_start;
            let bytes = (extent.clusters * cs - within).min((buf.len() - written) as u64) as usize;
            let target = &mut buf[written..written + bytes];
            match extent.lcn {
                Some(lcn) => disk.read(lcn * cs + within, target)?,
                None => target.fill(0),
            }
            written += bytes;
            cursor += bytes as u64;
        }
        Ok(())
    }

    pub fn disk_extents(&self, cluster_size: u32, offset: u64, length: u64) -> Result<Vec<(u64, u64)>> {
        if length == 0 {
            return Ok(Vec::new());
        }
        let cs = cluster_size as u64;
        let first_vcn = offset / cs;
        let last_vcn = (offset + length - 1) / cs;
        let mut cursor = offset;
        let mut remaining = length;
        let mut out = Vec::new();
        for extent in self.extents(first_vcn, last_vcn - first_vcn + 1)? {
            let within = cursor % cs;
            let bytes = (extent.clusters * cs - within).min(remaining);
            if let Some(lcn) = extent.lcn {
                out.push((lcn * cs + within, bytes));
            }
            cursor += bytes;
            remaining -= bytes;
        }
        Ok(out)
    }

    pub fn write_plain(&self, disk: &Disk, cluster_size: u32, offset: u64, buf: &[u8]) -> Result<()> {
        self.write_each(cluster_size, offset, buf, |at, piece| disk.write(at, piece))
    }

    pub fn write_direct(&self, disk: &Disk, cluster_size: u32, offset: u64, buf: &[u8]) -> Result<()> {
        self.write_each(cluster_size, offset, buf, |at, piece| disk.write_direct(at, piece))
    }

    fn write_each(&self, cluster_size: u32, offset: u64, buf: &[u8], mut put: impl FnMut(u64, &[u8]) -> std::io::Result<()>) -> Result<()> {
        if self.compressed || self.encrypted {
            return Err(Error::Unsupported("writing compressed or encrypted data".into()));
        }
        if buf.is_empty() {
            return Ok(());
        }
        let cs = cluster_size as u64;
        let first_vcn = offset / cs;
        let last_vcn = (offset + buf.len() as u64 - 1) / cs;
        let mut cursor = offset;
        let mut done = 0usize;
        for extent in self.extents(first_vcn, last_vcn - first_vcn + 1)? {
            let within = cursor % cs;
            let bytes = (extent.clusters * cs - within).min((buf.len() - done) as u64) as usize;
            let Some(lcn) = extent.lcn else {
                return Err(Error::Unsupported("writing into a sparse hole".into()));
            };
            put(lcn * cs + within, &buf[done..done + bytes])?;
            done += bytes;
            cursor += bytes as u64;
        }
        Ok(())
    }

    fn read_compressed(&self, disk: &Disk, cluster_size: u32, offset: u64, buf: &mut [u8]) -> Result<()> {
        if self.compression_unit == 0 || cluster_size > 4096 {
            return Err(Error::Unsupported(format!("compression unit {} with cluster size {cluster_size}", self.compression_unit)));
        }
        let cs = cluster_size as u64;
        let unit_clusters = 1u64 << self.compression_unit;
        let unit_bytes = unit_clusters * cs;
        let mut unit = vec![0u8; unit_bytes as usize];
        let mut cursor = offset;
        let end = offset + buf.len() as u64;
        while cursor < end {
            let index = cursor / unit_bytes;
            let unit_start = index * unit_bytes;
            self.load_unit(disk, cs, index * unit_clusters, unit_clusters, &mut unit)?;
            let from = (cursor - unit_start) as usize;
            let take = ((unit_start + unit_bytes).min(end) - cursor) as usize;
            let at = (cursor - offset) as usize;
            buf[at..at + take].copy_from_slice(&unit[from..from + take]);
            cursor += take as u64;
        }
        Ok(())
    }

    fn load_unit(&self, disk: &Disk, cs: u64, vcn: u64, unit_clusters: u64, unit: &mut [u8]) -> Result<()> {
        let mapped = self.cluster_count().saturating_sub(vcn).min(unit_clusters);
        let extents = if mapped == 0 { Vec::new() } else { self.extents(vcn, mapped)? };
        let allocated: u64 = extents.iter().filter(|e| e.lcn.is_some()).map(|e| e.clusters).sum();
        if allocated == 0 {
            unit.fill(0);
            return Ok(());
        }
        let mut raw = vec![0u8; (allocated * cs) as usize];
        let mut at = 0usize;
        for extent in extents.iter().filter(|e| e.lcn.is_some()) {
            let bytes = (extent.clusters * cs) as usize;
            disk.read(extent.lcn.unwrap() * cs, &mut raw[at..at + bytes])?;
            at += bytes;
        }
        if allocated == unit_clusters {
            unit.copy_from_slice(&raw);
            Ok(())
        } else {
            decompress_unit(&raw, unit)
        }
    }
}
