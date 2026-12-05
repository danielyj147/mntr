mod afp;

use ntfs::interop::{disk_to_mac, mac_to_disk};
use ntfs::mft::{AttributeType, well_known};
use ntfs::session::MARKER_STREAM;

use crate::errors::{FsError, FsResult};
use crate::items::{ItemId, inode};
use crate::mount::Filesystem;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XattrPolicy {
    CreateOnly,
    ReplaceOnly,
    Either,
}

impl Filesystem {
    pub fn xattr_names(&self, id: ItemId) -> FsResult<Vec<String>> {
        Ok(self.xattr_lengths(id)?.into_iter().map(|(name, _)| name).collect())
    }

    pub fn xattr_lengths(&self, id: ItemId) -> FsResult<Vec<(String, u64)>> {
        let _reader = self.shared.read();
        let volume = &self.shared.volume;
        let item = inode(volume, id)?;
        let mut found = Vec::new();
        for attribute in item.attributes()? {
            if attribute.kind() != AttributeType::DATA || attribute.name_length() == 0 || !starts_at_vcn_zero(&attribute) {
                continue;
            }
            let stream = String::from_utf16_lossy(&attribute.name_units());
            if is_marker(id, &stream) {
                continue;
            }
            let length = match attribute.non_resident() {
                Ok(layout) => layout.data_size,
                Err(_) => attribute.resident_value()?.len() as u64,
            };
            match afp::xattr_for(&stream) {
                Some(afp::FINDER_INFO) => {
                    let value = volume.read_stream(&item, AttributeType::DATA, &attribute.name_units())?;
                    if afp::finder_info(&value).is_some() {
                        found.push((afp::FINDER_INFO.to_string(), afp::FINDER_INFO_LENGTH as u64));
                    }
                }
                Some(mapped) => found.push((mapped.to_string(), length)),
                None => found.push((disk_to_mac(&stream), length)),
            }
        }
        found.sort();
        found.dedup_by(|a, b| a.0 == b.0);
        Ok(found)
    }

    pub fn xattr(&self, id: ItemId, name: &str) -> FsResult<Vec<u8>> {
        let stream = stream_name(id, name)?;
        let _reader = self.shared.read();
        let volume = &self.shared.volume;
        let item = inode(volume, id)?;
        if !item.has(AttributeType::DATA, &stream)? {
            return Err(FsError::NoAttribute);
        }
        let value = volume.read_stream(&item, AttributeType::DATA, &stream)?;
        if name == afp::FINDER_INFO {
            return afp::finder_info(&value).map(<[u8]>::to_vec).ok_or(FsError::NoAttribute);
        }
        Ok(value)
    }

    pub fn set_xattr(&self, id: ItemId, name: &str, value: &[u8], policy: XattrPolicy) -> FsResult<()> {
        let stream = stream_name(id, name)?;
        if name == afp::FINDER_INFO && value.len() != afp::FINDER_INFO_LENGTH {
            return Err(FsError::InvalidName(format!("{} must be {} bytes", afp::FINDER_INFO, afp::FINDER_INFO_LENGTH)));
        }
        self.shared
            .change(|v| {
                let item = v.inode_by_reference(id.reference())?;
                let existing = match item.has(AttributeType::DATA, &stream)? {
                    true => Some(v.read_stream(&item, AttributeType::DATA, &stream)?),
                    false => None,
                };
                let present = match (name, &existing) {
                    (afp::FINDER_INFO, Some(bytes)) => afp::finder_info(bytes).is_some(),
                    (_, existing) => existing.is_some(),
                };
                match (policy, present) {
                    (XattrPolicy::CreateOnly, true) => return Err(ntfs::Error::Exists),
                    (XattrPolicy::ReplaceOnly, false) => return Err(ntfs::Error::NotFound),
                    _ => {}
                }
                let stored = match name {
                    afp::FINDER_INFO => afp::with_finder_info(existing.as_deref(), value),
                    _ => value.to_vec(),
                };
                v.write_stream(id.reference(), &stream, 0, &stored)?;
                v.truncate_stream(id.reference(), &stream, stored.len() as u64)
            })
            .map_err(|e| match (policy, e) {
                (XattrPolicy::ReplaceOnly, FsError::NotFound) => FsError::NoAttribute,
                (_, other) => other,
            })
    }

    pub fn remove_xattr(&self, id: ItemId, name: &str) -> FsResult<()> {
        let stream = stream_name(id, name)?;
        self.shared.change(|v| v.remove_stream(id.reference(), &stream)).map_err(|e| match e {
            FsError::NotFound => FsError::NoAttribute,
            other => other,
        })
    }
}

fn is_marker(id: ItemId, stream: &str) -> bool {
    id.reference().record() == well_known::ROOT && stream == MARKER_STREAM
}

fn stream_name(id: ItemId, name: &str) -> FsResult<Vec<u16>> {
    let stream = match afp::stream_for(name) {
        Some(mapped) => mapped.to_string(),
        None => mac_to_disk(name),
    };
    let reserved = name.is_empty() || is_marker(id, &stream) || (afp::xattr_for(&stream).is_some() && afp::stream_for(name).is_none());
    if reserved {
        return Err(FsError::InvalidName(format!("xattr name {name:?} is reserved")));
    }
    Ok(stream.encode_utf16().collect())
}

fn starts_at_vcn_zero(attribute: &ntfs::mft::Attribute<'_>) -> bool {
    attribute.is_resident() || attribute.non_resident().is_ok_and(|n| n.lowest_vcn == 0)
}
