use crate::Volume;
use crate::allocation::ClusterExtent;
use crate::directory::{FileName, IndexEditor, Namespace};
use crate::error::{Error, Result};
use crate::files::{I30, validate_name};
use crate::mft::{AttributeType, FileReference};
use crate::volume::Inode;

impl Volume {
    pub fn remove(&self, parent: FileReference, name: &str) -> Result<()> {
        self.require_transaction()?;
        let units = validate_name(name)?;
        let parent_inode = self.inode_by_reference(parent)?;
        let target = self.directory(&parent_inode)?.find(self, &units)?.ok_or(Error::NotFound)?;
        let inode = self.inode_by_reference(target)?;
        if inode.is_directory() && !self.list(&inode)?.is_empty() {
            return Err(Error::NotEmpty);
        }
        let names: Vec<FileName> = inode.find(AttributeType::FILE_NAME, &[])?.iter().map(|a| a.resident_value().and_then(FileName::parse)).collect::<Result<_>>()?;
        let links = names.iter().filter(|n| n.namespace != Namespace::Dos).count();
        if links > 1 {
            return Err(Error::Unsupported(format!("removing one of {links} hard links of record {}", inode.number())));
        }
        if names.iter().any(|n| n.parent.record() != parent.record()) {
            return Err(Error::Unsupported(format!("record {} has names in other directories", inode.number())));
        }
        let mut editor = IndexEditor::open(self, parent.record(), &I30)?;
        for attribute in inode.find(AttributeType::FILE_NAME, &[])? {
            editor.remove(attribute.resident_value()?)?;
        }
        editor.flush()?;
        self.barrier();
        self.touch(parent.record(), false)?;
        self.discard(inode)
    }

    pub(crate) fn discard(&self, inode: Inode) -> Result<()> {
        let mut extents = Vec::new();
        for attribute in inode.attributes()? {
            if attribute.is_resident() {
                continue;
            }
            for run in attribute.non_resident()?.runs {
                if let Some(lcn) = run.lcn {
                    extents.push(ClusterExtent { lcn, length: run.length });
                }
            }
        }
        let Inode { mut base, extensions } = inode;
        self.release_record(&mut base)?;
        if !extensions.is_empty() {
            self.barrier();
        }
        for mut extension in extensions {
            self.release_record(&mut extension)?;
        }
        self.free_clusters(&extents)
    }
}
