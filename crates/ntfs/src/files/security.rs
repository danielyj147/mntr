use std::collections::HashMap;

use crate::Volume;
use crate::directory::Namespace;
use crate::error::Result;
use crate::mft::FileReference;
use crate::volume::Inode;

const SIBLINGS_SAMPLED: usize = 64;

#[derive(Default)]
pub struct InheritedSecurity {
    chosen: HashMap<(FileReference, bool), u32>,
}

impl Volume {
    pub(crate) fn inherited_security_id(&self, parent: &Inode, directory: bool) -> Result<u32> {
        let key = (parent.base.reference(), directory);
        if let Some(&id) = self.inherited_security.lock().unwrap_or_else(|p| p.into_inner()).chosen.get(&key) {
            return Ok(id);
        }
        let id = self.most_common_sibling_security(parent, directory)?;
        self.inherited_security.lock().unwrap_or_else(|p| p.into_inner()).chosen.insert(key, id);
        Ok(id)
    }

    fn most_common_sibling_security(&self, parent: &Inode, directory: bool) -> Result<u32> {
        let mut counts: HashMap<u32, usize> = HashMap::new();
        let siblings = self.list(parent)?.into_iter().filter(|e| e.file_name.namespace != Namespace::Dos).filter(|e| {
            let is_directory = e.file_name.attributes & crate::mft::FileAttributes::DUP_FILE_NAME_INDEX_PRESENT != 0;
            is_directory == directory && e.reference.record() >= 24
        });
        for entry in siblings.take(SIBLINGS_SAMPLED) {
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
