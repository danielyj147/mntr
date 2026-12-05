use std::collections::HashMap;

use crate::Volume;
use crate::directory::Namespace;
use crate::error::Result;
use crate::volume::Inode;

impl Volume {
    pub(crate) fn inherited_security_id(&self, parent: &Inode, directory: bool) -> Result<u32> {
        let mut counts: HashMap<u32, usize> = HashMap::new();
        for entry in self.list(parent)?.into_iter().filter(|e| e.file_name.namespace != Namespace::Dos) {
            let is_directory = entry.file_name.attributes & crate::mft::FileAttributes::DUP_FILE_NAME_INDEX_PRESENT != 0;
            if is_directory != directory || entry.reference.record() < 24 {
                continue;
            }
            let Ok(child) = self.inode_by_reference(entry.reference) else { continue };
            if let Some(id) = child.standard_information()?.security_id.filter(|&id| id != 0) {
                *counts.entry(id).or_default() += 1;
            }
        }
        if let Some((&id, _)) = counts.iter().max_by_key(|(id, count)| (**count, std::cmp::Reverse(**id))) {
            return Ok(id);
        }
        Ok(parent.standard_information()?.security_id.unwrap_or(0))
    }
}
