use crate::data::{Stream, StreamLayout};
use crate::error::{Result, corrupt};
use crate::mft::{Attribute, AttributeType, FileRecord, FileReference, StandardInformation};

#[derive(Clone)]
pub struct Inode {
    pub base: FileRecord,
    pub extensions: Vec<FileRecord>,
}

impl Inode {
    pub fn number(&self) -> u64 {
        self.base.number
    }

    pub fn reference(&self) -> FileReference {
        self.base.reference()
    }

    pub fn is_directory(&self) -> bool {
        self.base.is_directory()
    }

    pub fn records(&self) -> impl Iterator<Item = &FileRecord> {
        std::iter::once(&self.base).chain(self.extensions.iter())
    }

    pub fn attributes(&self) -> Result<Vec<Attribute<'_>>> {
        let mut all = Vec::new();
        for record in self.records() {
            for attribute in record.attributes() {
                all.push(attribute?);
            }
        }
        Ok(all)
    }

    pub fn find(&self, kind: AttributeType, name: &[u16]) -> Result<Vec<Attribute<'_>>> {
        Ok(self.attributes()?.into_iter().filter(|a| a.kind() == kind && a.name_units() == name).collect())
    }

    pub fn has(&self, kind: AttributeType, name: &[u16]) -> Result<bool> {
        Ok(!self.find(kind, name)?.is_empty())
    }

    pub fn standard_information(&self) -> Result<StandardInformation> {
        match self.find(AttributeType::STANDARD_INFORMATION, &[])?.first() {
            Some(a) => StandardInformation::parse(a.resident_value()?),
            None => corrupt(format!("record {} has no $STANDARD_INFORMATION", self.number())),
        }
    }

    pub fn stream(&self, kind: AttributeType, name: &[u16]) -> Result<Option<Stream>> {
        let mut extents = self.find(kind, name)?;
        if extents.is_empty() {
            return Ok(None);
        }
        if extents.len() == 1 && extents[0].is_resident() {
            return Ok(Some(Stream::Resident(extents[0].resident_value()?.to_vec())));
        }
        if extents.iter().any(|a| a.is_resident()) {
            return corrupt(format!("record {}: {} mixes resident and non-resident extents", self.number(), kind.label()));
        }
        let mut parsed = extents.drain(..).map(|a| Ok((a, a.non_resident()?))).collect::<Result<Vec<_>>>()?;
        parsed.sort_by_key(|(_, nr)| nr.lowest_vcn);
        let (first_attribute, first) = &parsed[0];
        if first.lowest_vcn != 0 {
            return corrupt(format!("record {}: {} has no extent starting at vcn 0", self.number(), kind.label()));
        }
        let mut runs = Vec::new();
        let mut expected_vcn = 0;
        for (_, extent) in &parsed {
            if extent.lowest_vcn != expected_vcn {
                return corrupt(format!("record {}: {} extent starts at vcn {} but previous ended at {expected_vcn}", self.number(), kind.label(), extent.lowest_vcn));
            }
            runs.extend_from_slice(&extent.runs);
            expected_vcn = extent.highest_vcn + 1;
        }
        Ok(Some(Stream::NonResident(StreamLayout {
            runs,
            allocated_size: first.allocated_size,
            data_size: first.data_size,
            initialized_size: first.initialized_size,
            compression_unit: first.compression_unit,
            compressed: first_attribute.is_compressed(),
            encrypted: first_attribute.is_encrypted(),
        })))
    }
}
