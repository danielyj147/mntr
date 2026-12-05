use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use mntr_nfs::appledouble;

const SYNTHESIZED: u64 = 1 << 62;
const SKIPPED_FOLDERS: [&str; 3] = [".Trashes", "System Volume Information", "$RECYCLE.BIN"];

fn walk(folder: &Path, tally: &mut BTreeMap<&'static str, usize>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        *tally.entry("unreadable folder").or_default() += 1;
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() && !SKIPPED_FOLDERS.contains(&name.as_str()) {
            walk(&entry.path(), tally);
            continue;
        }
        let Some(sibling) = name.strip_prefix("._").filter(|rest| kind.is_file() && !rest.is_empty()) else { continue };
        if entry.metadata().is_ok_and(|m| m.ino() >= SYNTHESIZED) {
            continue;
        }
        *tally.entry("'._' files").or_default() += 1;
        if !folder.join(sibling).exists() {
            *tally.entry("orphans").or_default() += 1;
            continue;
        }
        let Ok(bytes) = std::fs::read(entry.path()) else {
            *tally.entry("unreadable").or_default() += 1;
            continue;
        };
        match appledouble::decode_complete(&bytes) {
            Ok(contents) => {
                *tally.entry("fully understood").or_default() += 1;
                if appledouble::encode(&contents) == bytes {
                    *tally.entry("re-encode byte-for-byte").or_default() += 1;
                }
                if contents.finder_info.is_none() && contents.resource_fork.is_none() && contents.attributes.is_empty() {
                    *tally.entry("carry nothing").or_default() += 1;
                }
            }
            Err(_) => *tally.entry("NOT fully understood").or_default() += 1,
        }
    }
}

pub fn run(root: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let mut tally = BTreeMap::new();
    walk(&root, &mut tally);
    for (label, count) in &tally {
        println!("{count:>7}  {label}");
    }
    Ok(true)
}
