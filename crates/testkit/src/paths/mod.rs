use ntfs::Volume;
use ntfs::directory::FileName;
use ntfs::mft::{AttributeType, well_known};
use ntfs::volume::Inode;

pub fn file_names(inode: &Inode) -> ntfs::Result<Vec<FileName>> {
    Ok(inode.find(AttributeType::FILE_NAME, &[])?.iter().filter_map(|a| a.resident_value().ok()).filter_map(|v| FileName::parse(v).ok()).collect())
}

pub fn path_of(volume: &Volume, mut number: u64) -> ntfs::Result<Option<String>> {
    let mut components = Vec::new();
    while number != well_known::ROOT {
        let inode = volume.inode(number)?;
        let names = file_names(&inode)?;
        let Some(name) = names.iter().find(|n| !n.namespace.is_dos_only()) else { return Ok(None) };
        let Ok(text) = String::from_utf16(&name.name) else { return Ok(None) };
        if number < well_known::FIRST_USER || text.starts_with('$') || components.len() > 64 {
            return Ok(None);
        }
        components.push(text);
        number = name.parent.record();
    }
    components.reverse();
    Ok(Some(components.join("/")).filter(|p| !p.is_empty()))
}
