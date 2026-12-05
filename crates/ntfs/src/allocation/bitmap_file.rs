use crate::Volume;
use crate::data::Stream;
use crate::error::{Error, Result, corrupt};
use crate::mft::{AttributeType, resident_attribute};

pub struct BitmapFile<'v> {
    volume: &'v Volume,
    record: u64,
    kind: AttributeType,
    name: Vec<u16>,
}

impl<'v> BitmapFile<'v> {
    pub fn new(volume: &'v Volume, record: u64, kind: AttributeType, name: &[u16]) -> Self {
        Self { volume, record, kind, name: name.to_vec() }
    }

    pub fn len_bits(&self) -> Result<u64> {
        Ok(self.stream()?.size() * 8)
    }

    pub fn read(&self, first_byte: u64, buf: &mut [u8]) -> Result<usize> {
        self.stream()?.read(&self.volume.disk, self.volume.cluster_size(), first_byte, buf)
    }

    pub fn get(&self, bit: u64) -> Result<bool> {
        let mut byte = [0u8];
        if self.read(bit / 8, &mut byte)? == 0 {
            return Ok(false);
        }
        Ok(byte[0] & (1 << (bit % 8)) != 0)
    }

    pub fn set_range(&self, first: u64, count: u64, value: bool) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        let first_byte = first / 8;
        let last_byte = (first + count - 1) / 8;
        let mut bytes = vec![0u8; (last_byte - first_byte + 1) as usize];
        if self.read(first_byte, &mut bytes)? != bytes.len() {
            return corrupt(format!("bitmap of record {} too short for bit {}", self.record, first + count - 1));
        }
        for bit in first..first + count {
            let byte = &mut bytes[(bit / 8 - first_byte) as usize];
            let mask = 1u8 << (bit % 8);
            if (*byte & mask != 0) == value {
                return corrupt(format!("bit {bit} of record {} bitmap already {}", self.record, if value { "set" } else { "clear" }));
            }
            if value { *byte |= mask } else { *byte &= !mask }
        }
        self.write(first_byte, &bytes)?;
        if self.record == crate::mft::well_known::BITMAP && self.kind == AttributeType::DATA {
            self.volume.note_cluster_change(count, value);
        }
        Ok(())
    }

    fn write(&self, first_byte: u64, bytes: &[u8]) -> Result<()> {
        match self.stream()? {
            Stream::NonResident(layout) => layout.write_plain(&self.volume.disk, self.volume.cluster_size(), first_byte, bytes),
            Stream::Resident(mut value) => {
                value[first_byte as usize..first_byte as usize + bytes.len()].copy_from_slice(bytes);
                let inode = self.volume.inode(self.record)?;
                let mut record = inode.records().find(|r| r.slot(self.kind, &self.name).ok().flatten().is_some()).cloned().ok_or(Error::NotFound)?;
                let slot = record.slot(self.kind, &self.name)?.ok_or(Error::NotFound)?;
                record.replace_attribute(&slot, resident_attribute(self.kind, &self.name, &value, false))?;
                self.volume.write_record(&record)
            }
        }
    }

    fn stream(&self) -> Result<Stream> {
        let inode = self.volume.inode(self.record)?;
        inode.stream(self.kind, &self.name)?.ok_or(Error::NotFound)
    }
}
