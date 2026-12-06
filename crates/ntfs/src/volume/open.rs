use std::sync::{Arc, Mutex, RwLock};

use crate::data::Stream;
use crate::directory::{DirectoryEntry, Index, UpcaseTable};
use crate::disk::{BlockDevice, BootSector, Disk};
use crate::error::{Error, Result, corrupt};
use crate::files::InheritedSecurity;
use crate::mft::{AttributeType, FileRecord, FileReference, parse_attribute_list, well_known};
use crate::transaction::{BatchLimits, Frees, SyncObserver};
use crate::volume::inode::Inode;

pub struct Volume {
    pub disk: Disk,
    pub boot: BootSector,
    mft: RwLock<Stream>,
    pub upcase: UpcaseTable,
    pub(crate) writer: Mutex<()>,
    pub(crate) flush_turn: Mutex<()>,
    pub(crate) cluster_cursor: Mutex<u64>,
    pub(crate) frees: Mutex<Frees>,
    pub(crate) limits: Mutex<BatchLimits>,
    pub(crate) free_clusters: Mutex<crate::space::FreeClusters>,
    pub(crate) largest_free_hint: Mutex<Option<u64>>,
    pub(crate) sync_observer: Mutex<Option<SyncObserver>>,
    pub(crate) inherited_security: Mutex<InheritedSecurity>,
}

const I30: [u16; 4] = ['$' as u16, 'I' as u16, '3' as u16, '0' as u16];

impl Volume {
    pub fn open(device: Arc<dyn BlockDevice>) -> Result<Self> {
        let disk = Disk::new(device);
        let mut sector = vec![0u8; 512];
        disk.read(0, &mut sector)?;
        let boot = BootSector::parse(&sector)?;
        if boot.volume_size() > disk.size() + boot.cluster_size as u64 {
            return corrupt(format!("boot sector claims {} bytes but device holds {}", boot.volume_size(), disk.size()));
        }
        let mft = Self::bootstrap_mft(&disk, &boot)?;
        let mut volume = Self {
            disk,
            boot,
            mft: RwLock::new(mft),
            upcase: UpcaseTable::identity(),
            writer: Mutex::new(()),
            flush_turn: Mutex::new(()),
            cluster_cursor: Mutex::new(0),
            frees: Mutex::default(),
            limits: Mutex::default(),
            free_clusters: Mutex::default(),
            largest_free_hint: Mutex::default(),
            sync_observer: Mutex::default(),
            inherited_security: Mutex::default(),
        };
        let upcase = volume.inode(well_known::UPCASE)?;
        let table = volume.read_stream(&upcase, AttributeType::DATA, &[])?;
        volume.upcase = UpcaseTable::parse(&table)?;
        Ok(volume)
    }

    pub fn record_size(&self) -> u64 {
        self.boot.record_size as u64
    }

    pub fn cluster_size(&self) -> u32 {
        self.boot.cluster_size
    }

    pub fn record_count(&self) -> u64 {
        self.mft_stream().size() / self.record_size()
    }

    pub fn read_records(&self, first: u64, buf: &mut [u8]) -> Result<usize> {
        self.mft_stream().read(&self.disk, self.boot.cluster_size, first * self.record_size(), buf)
    }

    pub fn mft_stream(&self) -> Stream {
        self.mft.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub(crate) fn reload_mft(&self) -> Result<()> {
        let fresh = Self::bootstrap_mft(&self.disk, &self.boot)?;
        *self.mft.write().unwrap_or_else(|p| p.into_inner()) = fresh;
        Ok(())
    }

    pub fn record(&self, number: u64) -> Result<FileRecord> {
        let mut bytes = vec![0u8; self.boot.record_size as usize];
        if self.read_records(number, &mut bytes)? != bytes.len() {
            return corrupt(format!("record {number} beyond end of $MFT"));
        }
        FileRecord::parse(number, bytes)
    }

    pub fn inode(&self, number: u64) -> Result<Inode> {
        let base = self.record(number)?;
        if !base.in_use() {
            return Err(Error::NotFound);
        }
        if base.is_extension() {
            return corrupt(format!("record {number} is an extension of {}", base.base().record()));
        }
        Self::attach_extensions(base, |n| self.record(n), &self.disk, self.boot.cluster_size)
    }

    pub fn inode_by_reference(&self, reference: FileReference) -> Result<Inode> {
        let inode = self.inode(reference.record())?;
        if reference.sequence() != 0 && inode.base.sequence() != reference.sequence() {
            return Err(Error::NotFound);
        }
        Ok(inode)
    }

    pub fn root(&self) -> Result<Inode> {
        self.inode(well_known::ROOT)
    }

    pub fn read_stream(&self, inode: &Inode, kind: AttributeType, name: &[u16]) -> Result<Vec<u8>> {
        match inode.stream(kind, name)? {
            Some(stream) => stream.read_all(&self.disk, self.boot.cluster_size),
            None => Err(Error::NotFound),
        }
    }

    pub fn read_data(&self, inode: &Inode, name: &[u16], offset: u64, buf: &mut [u8]) -> Result<usize> {
        match inode.stream(AttributeType::DATA, name)? {
            Some(stream) => stream.read(&self.disk, self.boot.cluster_size, offset, buf),
            None if inode.is_directory() => Err(Error::IsADirectory),
            None => Err(Error::NotFound),
        }
    }

    pub fn directory(&self, inode: &Inode) -> Result<Index> {
        if !inode.has(AttributeType::INDEX_ROOT, &I30)? {
            return Err(Error::NotADirectory);
        }
        Index::load(inode, &I30)
    }

    pub fn list(&self, inode: &Inode) -> Result<Vec<DirectoryEntry>> {
        self.directory(inode)?.entries(self)
    }

    pub fn lookup(&self, directory: &Inode, name: &str) -> Result<FileReference> {
        let units: Vec<u16> = name.encode_utf16().collect();
        self.directory(directory)?.find(self, &units)?.ok_or(Error::NotFound)
    }

    pub fn resolve(&self, path: &str) -> Result<Inode> {
        let mut current = self.root()?;
        for component in path.split('/').filter(|c| !c.is_empty()) {
            let reference = self.lookup(&current, component)?;
            current = self.inode_by_reference(reference)?;
        }
        Ok(current)
    }

    fn bootstrap_mft(disk: &Disk, boot: &BootSector) -> Result<Stream> {
        let record_size = boot.record_size as usize;
        let mut bytes = vec![0u8; record_size];
        disk.read(boot.mft_lcn * boot.cluster_size as u64, &mut bytes)?;
        let base = FileRecord::parse(well_known::MFT, bytes)?;
        let partial = Inode { base: base.clone(), extensions: Vec::new() };
        let first_extent = partial.stream(AttributeType::DATA, &[])?.ok_or_else(|| Error::Corrupt("$MFT has no $DATA".into()))?;
        let read_partial = |n: u64| -> Result<FileRecord> {
            let mut raw = vec![0u8; record_size];
            first_extent.read(disk, boot.cluster_size, n * record_size as u64, &mut raw)?;
            FileRecord::parse(n, raw)
        };
        let inode = Self::attach_extensions(base, read_partial, disk, boot.cluster_size)?;
        inode.stream(AttributeType::DATA, &[])?.ok_or_else(|| Error::Corrupt("$MFT has no $DATA".into()))
    }

    fn attach_extensions(base: FileRecord, read: impl Fn(u64) -> Result<FileRecord>, disk: &Disk, cluster_size: u32) -> Result<Inode> {
        let mut inode = Inode { base, extensions: Vec::new() };
        let Some(list) = inode.stream(AttributeType::ATTRIBUTE_LIST, &[])? else {
            return Ok(inode);
        };
        let entries = parse_attribute_list(&list.read_all(disk, cluster_size)?)?;
        let mut wanted: Vec<FileReference> = entries.iter().map(|e| e.record).filter(|r| r.record() != inode.base.number).collect();
        wanted.sort();
        wanted.dedup();
        for reference in wanted {
            let extension = read(reference.record())?;
            if extension.base().record() != inode.base.number || extension.sequence() != reference.sequence() {
                return corrupt(format!("record {} lists extension {} that belongs to {}", inode.base.number, reference.record(), extension.base().record()));
            }
            inode.extensions.push(extension);
        }
        Ok(inode)
    }
}
