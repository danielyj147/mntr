use std::fs;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    ReadWrite,
    ReadOnly,
    Macos,
    Unmounted,
    Asleep,
}

impl State {
    pub fn word(&self) -> &'static str {
        match self {
            State::ReadWrite => "read-write",
            State::ReadOnly => "read-only",
            State::Macos => "macos-driver",
            State::Unmounted => "unmounted",
            State::Asleep => "unmounted-for-sleep",
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        [State::ReadWrite, State::ReadOnly, State::Macos, State::Unmounted, State::Asleep].into_iter().find(|s| s.word() == word)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub label: String,
    pub state: State,
    pub mount_point: String,
    pub reason: String,
}

pub fn write(path: &Path, entries: &[Entry]) -> io::Result<()> {
    let mut text = String::new();
    for entry in entries {
        let fields = [entry.id.as_str(), entry.label.as_str(), entry.state.word(), entry.mount_point.as_str(), entry.reason.as_str()];
        text.push_str(&fields.iter().map(|f| clean(f)).collect::<Vec<_>>().join("\t"));
        text.push('\n');
    }
    let staging = path.with_extension("staging");
    fs::write(&staging, text)?;
    fs::rename(&staging, path)
}

pub fn read(path: &Path) -> io::Result<Vec<Entry>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let [id, label, state, mount_point, reason] = fields[..] else {
                return None;
            };
            Some(Entry { id: id.into(), label: label.into(), state: State::from_word(state)?, mount_point: mount_point.into(), reason: reason.into() })
        })
        .collect())
}

fn clean(field: &str) -> String {
    field.replace(['\t', '\n', '\r'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_neutralises_separators() {
        let path = std::env::temp_dir().join(format!("mntr-snapshot-{}", std::process::id()));
        let entries = vec![
            Entry { id: "disk4s2".into(), label: "Tab\there".into(), state: State::ReadOnly, mount_point: "/Volumes/Tab here".into(), reason: "Windows is hibernated".into() },
            Entry { id: "disk9s1".into(), label: "B".into(), state: State::ReadWrite, mount_point: "/Volumes/B".into(), reason: String::new() },
        ];
        write(&path, &entries).unwrap();
        let back = read(&path).unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].label, "Tab here");
        assert_eq!(back[1], entries[1]);
        fs::remove_file(&path).unwrap();
        assert!(read(&path).unwrap().is_empty());
    }
}
