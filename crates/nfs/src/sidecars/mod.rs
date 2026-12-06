use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Mutex;

use mntr_fs::{Filesystem, FsError, FsResult, ItemId, Kind, XattrPolicy};

use crate::appledouble::{self, Contents};

const PREFIX: &str = "._";
const FINDER_INFO: &str = "com.apple.FinderInfo";
const RESOURCE_FORK: &str = "com.apple.ResourceFork";

pub fn sibling_of(name: &str) -> Option<&str> {
    name.strip_prefix(PREFIX).filter(|rest| !rest.is_empty() && *rest != "." && *rest != "..")
}

#[derive(Default)]
pub struct Sidecars {
    pending: Mutex<HashMap<u64, Vec<u8>>>,
    merged: Mutex<HashMap<u64, u64>>,
    spilled: Mutex<HashMap<u64, u64>>,
    emptied: Mutex<HashSet<u64>>,
}

fn read_file(fs: &Filesystem, file: ItemId) -> FsResult<Vec<u8>> {
    let mut bytes = vec![0u8; fs.attributes(file)?.size as usize];
    let mut at = 0;
    while at < bytes.len() {
        match fs.read(file, at as u64, &mut bytes[at..])? {
            0 => break,
            got => at += got,
        }
    }
    bytes.truncate(at);
    Ok(bytes)
}

fn stored(fs: &Filesystem, sibling: ItemId) -> FsResult<Contents> {
    let mut contents = Contents::default();
    for name in fs.xattr_names(sibling)? {
        let value = match fs.xattr(sibling, &name) {
            Ok(value) => value,
            Err(FsError::NoAttribute) => continue,
            Err(e) => return Err(e),
        };
        match name.as_str() {
            FINDER_INFO => contents.finder_info = value.as_slice().try_into().ok(),
            RESOURCE_FORK => contents.resource_fork = Some(value).filter(|v| !v.is_empty()),
            _ => contents.attributes.push((name, value)),
        }
    }
    Ok(contents)
}

fn desired(contents: Contents) -> BTreeMap<String, Vec<u8>> {
    let mut wanted: BTreeMap<String, Vec<u8>> = contents.attributes.into_iter().collect();
    if let Some(info) = contents.finder_info {
        wanted.insert(FINDER_INFO.into(), info.to_vec());
    }
    if let Some(fork) = contents.resource_fork {
        wanted.insert(RESOURCE_FORK.into(), fork);
    }
    wanted
}

fn store(fs: &Filesystem, sibling: ItemId, contents: Contents) -> FsResult<()> {
    let wanted = desired(contents);
    let present = desired(stored(fs, sibling)?);
    for (name, value) in &wanted {
        if present.get(name) != Some(value) {
            fs.set_xattr(sibling, name, value, XattrPolicy::Either)?;
        }
    }
    for name in present.keys().filter(|name| !wanted.contains_key(*name)) {
        fs.remove_xattr(sibling, name)?;
    }
    Ok(())
}

impl Sidecars {
    pub fn alias(&self, merged_file: ItemId, sibling: ItemId) {
        self.merged.lock().unwrap_or_else(|p| p.into_inner()).insert(merged_file.0, sibling.0);
    }

    pub fn alias_of(&self, item: ItemId) -> Option<ItemId> {
        self.merged.lock().unwrap_or_else(|p| p.into_inner()).get(&item.0).map(|&sibling| ItemId(sibling))
    }

    fn emptied(&self) -> std::sync::MutexGuard<'_, HashSet<u64>> {
        self.emptied.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn spilled_file(&self, sibling: ItemId) -> Option<ItemId> {
        self.spilled.lock().unwrap_or_else(|p| p.into_inner()).get(&sibling.0).map(|&file| ItemId(file))
    }

    fn spill(&self, fs: &Filesystem, sibling: ItemId, bytes: &[u8]) -> FsResult<()> {
        let (directory, name) = fs.place(sibling)?;
        let sidecar = format!("{PREFIX}{name}");
        let file = match fs.lookup(directory, &sidecar) {
            Ok(found) => found.id,
            Err(FsError::NotFound) => fs.create(directory, &sidecar, Kind::File)?.id,
            Err(e) => return Err(e),
        };
        fs.write(file, 0, bytes)?;
        fs.truncate(file, bytes.len() as u64)?;
        self.spilled.lock().unwrap_or_else(|p| p.into_inner()).insert(sibling.0, file.0);
        Ok(())
    }

    pub fn content(&self, fs: &Filesystem, sibling: ItemId) -> FsResult<Option<Vec<u8>>> {
        if let Some(buffer) = self.pending.lock().unwrap_or_else(|p| p.into_inner()).get(&sibling.0) {
            return Ok(Some(buffer.clone()));
        }
        if let Some(file) = self.spilled_file(sibling) {
            match read_file(fs, file) {
                Ok(bytes) => return Ok(Some(bytes)),
                Err(_) => {
                    self.spilled.lock().unwrap_or_else(|p| p.into_inner()).remove(&sibling.0);
                }
            }
        }
        let contents = stored(fs, sibling)?;
        let present = !contents.is_empty() || self.emptied().contains(&sibling.0);
        Ok(present.then(|| appledouble::encode(&contents)))
    }

    pub fn create(&self, fs: &Filesystem, sibling: ItemId) -> FsResult<()> {
        let current = self.content(fs, sibling)?.unwrap_or_default();
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).entry(sibling.0).or_insert(current);
        Ok(())
    }

    pub fn write(&self, fs: &Filesystem, sibling: ItemId, offset: u64, data: &[u8]) -> FsResult<()> {
        let current = self.content(fs, sibling)?.unwrap_or_default();
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        let buffer = pending.entry(sibling.0).or_insert(current);
        let end = offset as usize + data.len();
        if buffer.len() < end {
            buffer.resize(end, 0);
        }
        buffer[offset as usize..end].copy_from_slice(data);
        Ok(())
    }

    pub fn truncate(&self, fs: &Filesystem, sibling: ItemId, size: u64) -> FsResult<()> {
        let current = self.content(fs, sibling)?.unwrap_or_default();
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        pending.entry(sibling.0).or_insert(current).resize(size as usize, 0);
        Ok(())
    }

    pub fn commit(&self, fs: &Filesystem, sibling: ItemId) -> FsResult<()> {
        let Some(buffer) = self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&sibling.0) else { return Ok(()) };
        match appledouble::decode(&buffer) {
            Ok(_) if self.spilled_file(sibling).is_some() => self.spill(fs, sibling, &buffer),
            Ok(contents) => {
                match contents.is_empty() {
                    true => self.emptied().insert(sibling.0),
                    false => self.emptied().remove(&sibling.0),
                };
                match store(fs, sibling, contents) {
                    Err(FsError::NoSpace(_)) => self.spill(fs, sibling, &buffer),
                    other => other,
                }
            }
            Err(_) if buffer.is_empty() => Ok(()),
            Err(_) => {
                self.pending.lock().unwrap_or_else(|p| p.into_inner()).insert(sibling.0, buffer);
                Ok(())
            }
        }
    }

    pub fn remove(&self, fs: &Filesystem, sibling: ItemId) -> FsResult<()> {
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&sibling.0);
        self.emptied().remove(&sibling.0);
        if self.spilled.lock().unwrap_or_else(|p| p.into_inner()).remove(&sibling.0).is_some() {
            let (directory, name) = fs.place(sibling)?;
            match fs.remove(directory, &format!("{PREFIX}{name}")) {
                Ok(()) | Err(FsError::NotFound) => {}
                Err(e) => return Err(e),
            }
        }
        store(fs, sibling, Contents::default())
    }

    pub fn exists(&self, fs: &Filesystem, sibling: ItemId) -> FsResult<bool> {
        Ok(self.content(fs, sibling)?.is_some())
    }

    pub fn synthesized_size(&self, fs: &Filesystem, directory: ItemId, sibling: ItemId, sibling_name: &str) -> Option<u64> {
        let name = format!("{PREFIX}{sibling_name}");
        if name.len() > 255 {
            return None;
        }
        let size = self.size(fs, sibling)?;
        matches!(fs.lookup(directory, &name), Err(FsError::NotFound)).then_some(size)
    }

    fn size(&self, fs: &Filesystem, sibling: ItemId) -> Option<u64> {
        if let Some(buffer) = self.pending.lock().unwrap_or_else(|p| p.into_inner()).get(&sibling.0) {
            return Some(buffer.len() as u64);
        }
        if let Some(file) = self.spilled_file(sibling) {
            return fs.attributes(file).ok().map(|a| a.size);
        }
        let lengths = fs.xattr_lengths(sibling).ok()?;
        let fork = lengths.iter().find(|(name, _)| name == RESOURCE_FORK).map_or(0, |(_, length)| *length);
        let others: Vec<(&str, u64)> = lengths.iter().filter(|(name, _)| name != FINDER_INFO && name != RESOURCE_FORK).map(|(name, length)| (name.as_str(), *length)).collect();
        let finder = lengths.iter().any(|(name, _)| name == FINDER_INFO);
        (finder || fork > 0 || !others.is_empty()).then(|| appledouble::encoded_size(others, fork))
    }
}
