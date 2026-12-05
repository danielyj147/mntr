use crate::Volume;
use crate::directory::IndexEditor;
use crate::error::{Error, Result};
use crate::files::{I30, duplicated_of, nt_now};
use crate::mft::{AttributeType, FileAttributes, FileRecord, FileReference, resident_attribute};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Times {
    pub created: Option<u64>,
    pub modified: Option<u64>,
    pub changed: Option<u64>,
    pub accessed: Option<u64>,
}

impl Times {
    pub fn modification(now: u64) -> Self {
        Self { created: None, modified: Some(now), changed: Some(now), accessed: Some(now) }
    }
}

impl Volume {
    pub fn set_times(&self, file: FileReference, times: Times) -> Result<()> {
        self.require_transaction()?;
        let record = self.inode_by_reference(file)?.base;
        self.disk.unordered(|| self.update_standard_information(record, times, None))
    }

    pub(crate) fn touch_change(&self, record: u64) -> Result<()> {
        let record = self.record(record)?;
        let now = nt_now();
        self.disk.unordered(|| self.update_standard_information(record, Times { changed: Some(now), ..Times::default() }, None))
    }

    pub(crate) fn touch(&self, record: u64, archive: bool) -> Result<()> {
        let record = self.record(record)?;
        let attributes = archive.then_some(FileAttributes::ARCHIVE);
        self.disk.unordered(|| self.update_standard_information(record, Times::modification(nt_now()), attributes))
    }

    fn update_standard_information(&self, mut record: FileRecord, times: Times, add_attributes: Option<u32>) -> Result<()> {
        let slot = record.slot(AttributeType::STANDARD_INFORMATION, &[])?.ok_or(Error::NotFound)?;
        let mut value = record.bytes()[slot.offset..slot.offset + slot.length].to_vec();
        let value_offset = u16::from_le_bytes([value[0x14], value[0x15]]) as usize;
        let value_length = u32::from_le_bytes(value[0x10..0x14].try_into().unwrap()) as usize;
        let mut si = value[value_offset..value_offset + value_length].to_vec();
        for (at, time) in [(0x00, times.created), (0x08, times.modified), (0x10, times.changed), (0x18, times.accessed)] {
            if let Some(time) = time {
                si[at..at + 8].copy_from_slice(&time.to_le_bytes());
            }
        }
        if let Some(bits) = add_attributes {
            let current = u32::from_le_bytes(si[0x20..0x24].try_into().unwrap());
            si[0x20..0x24].copy_from_slice(&(current | bits).to_le_bytes());
        }
        value = resident_attribute(AttributeType::STANDARD_INFORMATION, &[], &si, false);
        record.replace_attribute(&slot, value)?;
        self.write_record(&record)?;
        self.sync_duplicated(record.number, false)
    }

    pub(crate) fn refresh_names(&self, number: u64) -> Result<()> {
        self.disk.unordered(|| self.sync_duplicated(number, false))
    }

    pub(crate) fn resync_names(&self, number: u64) -> Result<()> {
        self.disk.unordered(|| self.sync_duplicated(number, true))
    }

    fn sync_duplicated(&self, number: u64, rewrite_index: bool) -> Result<()> {
        let inode = self.inode(number)?;
        let duplicated = duplicated_of(&inode)?;
        let mut record = inode.base.clone();
        let mut names = Vec::new();
        for slot in record.slots()?.into_iter().filter(|s| s.kind == AttributeType::FILE_NAME) {
            let bytes = &record.bytes()[slot.offset..slot.offset + slot.length];
            let value_offset = u16::from_le_bytes([bytes[0x14], bytes[0x15]]) as usize;
            let value_length = u32::from_le_bytes(bytes[0x10..0x14].try_into().unwrap()) as usize;
            let old = bytes[value_offset..value_offset + value_length].to_vec();
            let mut new = old.clone();
            duplicated.apply(&mut new);
            if new != old || rewrite_index {
                let mut attribute = bytes.to_vec();
                attribute[value_offset..value_offset + value_length].copy_from_slice(&new);
                names.push((slot.offset, attribute, old, new));
            }
        }
        if names.is_empty() {
            return Ok(());
        }
        for (offset, attribute, _, _) in &names {
            record.bytes_mut()[*offset..*offset + attribute.len()].copy_from_slice(attribute);
        }
        self.write_record(&record)?;
        let reference = record.reference();
        for (_, _, old, new) in names {
            let parent = FileReference(u64::from_le_bytes(old[0..8].try_into().unwrap()));
            let mut editor = IndexEditor::open(self, parent.record(), &I30)?;
            match editor.replace_key(&old, new, reference.0) {
                Ok(()) => editor.flush()?,
                Err(Error::NotFound) => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}
