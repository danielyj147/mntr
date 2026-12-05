use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::disks;

const INDEX: &str = ".mntr-trash-index";
const SYSTEM_TRASH: &str = "/usr/bin/trash";

unsafe extern "C" {
    fn getuid() -> u32;
}

pub fn mntr_volumes() -> Vec<PathBuf> {
    disks::mount_table().unwrap_or_default().into_iter().filter(|m| m.kind == "nfs" && m.device.starts_with("127.0.0.1:/mntr-")).map(|m| PathBuf::from(m.path)).collect()
}

fn volume_of(path: &Path, volumes: &[PathBuf]) -> Option<PathBuf> {
    volumes.iter().find(|v| path.starts_with(v) && path != v.as_path()).cloned()
}

pub fn folder_on(volume: &Path) -> PathBuf {
    volume.join(".Trashes").join(unsafe { getuid() }.to_string())
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn free_name(folder: &Path, name: &str) -> PathBuf {
    let first = folder.join(name);
    if !exists(&first) {
        return first;
    }
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    };
    (2..).map(|n| folder.join(format!("{stem} {n}{extension}"))).find(|candidate| !exists(candidate)).unwrap()
}

fn move_into_trash(volume: &Path, path: &Path) -> Result<PathBuf, String> {
    if path.starts_with(volume.join(".Trashes")) {
        return Err("is already in the trash".into());
    }
    let folder = folder_on(volume);
    fs::create_dir_all(&folder).map_err(|e| format!("cannot create {}: {e}", folder.display()))?;
    let name = path.file_name().ok_or("has no name")?.to_string_lossy().into_owned();
    let target = free_name(&folder, &name);
    fs::rename(path, &target).map_err(|e| e.to_string())?;
    let when = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let stored = target.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if let Ok(mut index) = OpenOptions::new().create(true).append(true).open(folder.join(INDEX)) {
        let _ = writeln!(index, "{stored}\t{}\t{when}", path.display());
    }
    Ok(target)
}

const SYNTHESIZED_FILE_ID: u64 = 1 << 62;

fn sibling_of_sidecar(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?.to_str()?;
    let sibling = name.strip_prefix("._").filter(|rest| !rest.is_empty())?;
    Some(path.with_file_name(sibling))
}

fn is_synthesized(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path).is_ok_and(|m| m.ino() >= SYNTHESIZED_FILE_ID)
}

pub fn trash(paths: &[String]) -> Result<Vec<String>, String> {
    let volumes = mntr_volumes();
    let mut said = Vec::new();
    let mut problems = Vec::new();
    let mut elsewhere = Vec::new();
    let mut requested: Vec<PathBuf> = paths.iter().map(|raw| std::path::absolute(raw).map_err(|e| format!("{raw}: {e}"))).collect::<Result<_, _>>()?;
    requested.sort_by_key(|path| sibling_of_sidecar(path).is_some());
    let synthesized: Vec<bool> = requested.iter().map(|path| is_synthesized(path)).collect();
    for (path, synthesized) in requested.iter().zip(synthesized) {
        let path = path.clone();
        let sibling_requested = sibling_of_sidecar(&path).is_some_and(|sibling| requested.contains(&sibling));
        if sibling_requested && (synthesized || !exists(&path)) {
            continue;
        }
        if synthesized {
            problems.push(format!("{}: holds the extended attributes of the file beside it; it is not a separate file", path.display()));
            continue;
        }
        if !exists(&path) {
            problems.push(format!("{}: no such file", path.display()));
            continue;
        }
        match volume_of(&path, &volumes) {
            Some(volume) => match move_into_trash(&volume, &path) {
                Ok(target) => said.push(format!("{} -> {}", path.display(), target.display())),
                Err(problem) => problems.push(format!("{}: {problem}", path.display())),
            },
            None => elsewhere.push(path),
        }
    }
    if !elsewhere.is_empty() {
        match Command::new(SYSTEM_TRASH).arg("-s").args(&elsewhere).status() {
            Ok(status) if status.success() => said.push(format!("{} item(s) moved to the macOS Trash", elsewhere.len())),
            Ok(_) | Err(_) => problems.push(format!("macOS could not trash {} item(s)", elsewhere.len())),
        }
    }
    match problems.is_empty() {
        true => Ok(said),
        false => Err(problems.join("\n")),
    }
}

struct Trashed {
    volume: PathBuf,
    stored: String,
    original: PathBuf,
    when: u64,
}

fn trashed() -> Vec<Trashed> {
    let mut found = Vec::new();
    for volume in mntr_volumes() {
        let folder = folder_on(&volume);
        let Ok(index) = fs::read_to_string(folder.join(INDEX)) else { continue };
        for line in index.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let [stored, original, when] = fields.as_slice() else { continue };
            if exists(&folder.join(stored)) {
                found.push(Trashed { volume: volume.clone(), stored: stored.to_string(), original: PathBuf::from(original), when: when.parse().unwrap_or(0) });
            }
        }
    }
    found
}

pub fn list() -> Vec<String> {
    let items = trashed();
    if items.is_empty() {
        return vec!["the trash on mntr volumes is empty".into()];
    }
    items.iter().map(|t| format!("{}\t{}\t(from {}, trashed {})", t.volume.display(), t.stored, t.original.display(), t.when)).collect()
}

pub fn restore(name: &str) -> Result<String, String> {
    let item = trashed().into_iter().rev().find(|t| t.stored == name).ok_or_else(|| format!("{name} is not in the trash of any mntr volume"))?;
    if exists(&item.original) {
        return Err(format!("{} already exists; move it away first", item.original.display()));
    }
    fs::rename(folder_on(&item.volume).join(&item.stored), &item.original).map_err(|e| e.to_string())?;
    Ok(format!("restored {}", item.original.display()))
}

pub fn empty() -> Result<String, String> {
    let mut removed = 0;
    for volume in mntr_volumes() {
        let folder = folder_on(&volume);
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let outcome = match entry.file_type() {
                Ok(kind) if kind.is_dir() => fs::remove_dir_all(&path),
                _ => fs::remove_file(&path),
            };
            outcome.map_err(|e| format!("{}: {e}", path.display()))?;
            if entry.file_name() != INDEX {
                removed += 1;
            }
        }
    }
    Ok(format!("emptied the trash on mntr volumes: {removed} item(s) deleted"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_numbered_names_that_keep_the_extension() {
        let folder = std::env::temp_dir().join(format!("mntr-trash-test-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("clip.mp4"), b"").unwrap();
        fs::write(folder.join("clip 2.mp4"), b"").unwrap();
        fs::write(folder.join(".hidden"), b"").unwrap();
        assert_eq!(free_name(&folder, "clip.mp4"), folder.join("clip 3.mp4"));
        assert_eq!(free_name(&folder, "new.txt"), folder.join("new.txt"));
        assert_eq!(free_name(&folder, ".hidden"), folder.join(".hidden 2"));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_paths_inside_a_volume_belong_to_it() {
        let volumes = vec![PathBuf::from("/Volumes/Archive")];
        assert_eq!(volume_of(Path::new("/Volumes/Archive/a/b.txt"), &volumes), Some(PathBuf::from("/Volumes/Archive")));
        assert_eq!(volume_of(Path::new("/Volumes/Archive"), &volumes), None);
        assert_eq!(volume_of(Path::new("/Volumes/Archive1/x"), &volumes), None);
    }
}
