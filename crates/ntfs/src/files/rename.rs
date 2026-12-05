use crate::Volume;
use crate::directory::{FileName, IndexEditor, NodeEntry};
use crate::error::{Error, Result};
use crate::files::create::file_name_value;
use crate::files::{I30, duplicated_of, namespace_for, nt_now, validate_name};
use crate::mft::{AttributeType, FileRecord, FileReference, resident_attribute, well_known};
use crate::volume::Inode;

impl Volume {
    pub fn rename(&self, from_parent: FileReference, from: &str, to_parent: FileReference, to: &str, replace: bool) -> Result<()> {
        self.require_transaction()?;
        let from_units = validate_name(from)?;
        let to_units = validate_name(to)?;
        if from_parent.record() == to_parent.record() && from_units == to_units {
            return Ok(());
        }
        let source_ref = self.directory(&self.inode_by_reference(from_parent)?)?.find(self, &from_units)?.ok_or(Error::NotFound)?;
        let source = self.single_link(source_ref)?;
        let destination_parent = self.inode_by_reference(to_parent)?;
        if source.is_directory() {
            self.refuse_cycle(source.number(), &destination_parent)?;
        }
        let existing = self.directory(&destination_parent)?.find(self, &to_units)?;
        let victim = match existing {
            Some(found) if found.record() == source.number() => None,
            Some(_) if !replace => return Err(Error::Exists),
            Some(found) => Some(self.replaceable(&source, found)?),
            None => None,
        };

        let old_names = file_names(&source.base)?;
        let new_key = {
            let duplicated = duplicated_of(&source)?;
            let mut value = file_name_value(to_parent, nt_now(), duplicated.attributes, namespace_for(&to_units), &to_units);
            duplicated.apply(&mut value);
            value
        };
        let mut record = source.base.clone();
        self.insert_listed(&mut record, resident_attribute(AttributeType::FILE_NAME, &[], &new_key, true))?;
        record.set_link_count(record.slots()?.iter().filter(|s| s.kind == AttributeType::FILE_NAME).count() as u16);
        self.write_record(&record)?;
        self.barrier();

        let reference = record.reference();
        let mut destination = IndexEditor::open_for_insert(self, to_parent.record(), &I30)?;
        match &victim {
            Some(victim) => destination.replace_key(&victim.key, new_key.clone(), reference.0)?,
            None => destination.insert(NodeEntry::leaf(reference.0, new_key.clone()))?,
        }
        destination.flush()?;
        self.barrier();

        let mut origin = IndexEditor::open(self, from_parent.record(), &I30)?;
        for (_, value) in &old_names {
            origin.remove(value)?;
        }
        origin.flush()?;
        self.barrier();

        let mut record = self.record(source.number())?;
        for (offset, value) in file_names(&record)?.into_iter().rev() {
            if old_names.iter().any(|(_, old)| *old == value) {
                let slot = record.slots()?.into_iter().find(|s| s.offset == offset).ok_or(Error::NotFound)?;
                self.remove_listed(&mut record, &slot)?;
            }
        }
        record.set_link_count(1);
        self.write_record(&record)?;
        self.barrier();

        if let Some(victim) = victim {
            self.discard(victim.inode)?;
        }
        self.touch(from_parent.record(), false)?;
        if to_parent.record() != from_parent.record() {
            self.touch(to_parent.record(), false)?;
        }
        self.touch_change(source.number())
    }

    fn single_link(&self, reference: FileReference) -> Result<Inode> {
        let inode = self.inode_by_reference(reference)?;
        let links = file_names(&inode.base)?.iter().filter(|(_, v)| v[0x41] != 2).count();
        if links != 1 {
            return Err(Error::Unsupported(format!("renaming record {} with {links} hard links", inode.number())));
        }
        Ok(inode)
    }

    fn refuse_cycle(&self, moving: u64, destination: &Inode) -> Result<()> {
        let mut cursor = destination.clone();
        for _ in 0..4096 {
            if cursor.number() == moving {
                return Err(Error::InvalidName("cannot move a directory inside itself".into()));
            }
            if cursor.number() == well_known::ROOT {
                return Ok(());
            }
            let parent = cursor.find(AttributeType::FILE_NAME, &[])?.first().map(|a| a.resident_value().and_then(FileName::parse)).transpose()?.ok_or(Error::NotFound)?.parent;
            cursor = self.inode_by_reference(parent)?;
        }
        Err(Error::Corrupt("directory chain does not reach the root".into()))
    }

    fn replaceable(&self, source: &Inode, found: FileReference) -> Result<Victim> {
        let inode = self.single_link(found)?;
        match (source.is_directory(), inode.is_directory()) {
            (false, true) => return Err(Error::IsADirectory),
            (true, false) => return Err(Error::NotADirectory),
            (true, true) if !self.list(&inode)?.is_empty() => return Err(Error::NotEmpty),
            _ => {}
        }
        let names = file_names(&inode.base)?;
        if names.len() != 1 {
            return Err(Error::Unsupported(format!("replacing record {} which carries {} names", inode.number(), names.len())));
        }
        Ok(Victim { key: names[0].1.clone(), inode })
    }
}

struct Victim {
    key: Vec<u8>,
    inode: Inode,
}

fn file_names(record: &FileRecord) -> Result<Vec<(usize, Vec<u8>)>> {
    let mut out = Vec::new();
    for slot in record.slots()?.into_iter().filter(|s| s.kind == AttributeType::FILE_NAME) {
        let bytes = &record.bytes()[slot.offset..slot.offset + slot.length];
        let value_offset = u16::from_le_bytes([bytes[0x14], bytes[0x15]]) as usize;
        let value_length = u32::from_le_bytes(bytes[0x10..0x14].try_into().unwrap()) as usize;
        out.push((slot.offset, bytes[value_offset..value_offset + value_length].to_vec()));
    }
    Ok(out)
}
