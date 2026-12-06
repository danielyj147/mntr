use std::fs;
use std::path::Path;
use std::time::Duration;

use mntr_fs::Durability;

pub const STANDARD_WINDOW: Duration = Duration::from_secs(1);
const FILE_NAME: &str = "writes";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    Standard,
    Strict,
}

impl Writes {
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "standard" => Some(Writes::Standard),
            "strict" => Some(Writes::Strict),
            _ => None,
        }
    }

    pub fn of(durability: Durability) -> Self {
        match durability {
            Durability::OnCommit => Writes::Strict,
            Durability::Within(_) => Writes::Standard,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Writes::Standard => "standard",
            Writes::Strict => "strict",
        }
    }

    pub fn durability(self) -> Durability {
        match self {
            Writes::Standard => Durability::Within(STANDARD_WINDOW),
            Writes::Strict => Durability::OnCommit,
        }
    }

    pub fn describe(self) -> String {
        match self {
            Writes::Standard => "writes: standard (closing a file or calling fsync does not wait for the disk; changes reach it within about a second, a few seconds on a busy hard drive; unplugging the drive or a power cut loses only those last changes and leaves the volume consistent; eject, sleep and shutdown save everything first; sudo mntr writes strict makes close and fsync wait)".into(),
            Writes::Strict => "writes: strict (every closed file and every fsync is on the disk before the app continues; small files are about ten times slower on a hard drive)".into(),
        }
    }

    pub fn load(settings_dir: &Path) -> Self {
        fs::read_to_string(settings_dir.join(FILE_NAME)).ok().and_then(|word| Self::parse(word.trim())).unwrap_or(Writes::Standard)
    }

    pub fn save(self, settings_dir: &Path) -> std::io::Result<()> {
        fs::create_dir_all(settings_dir)?;
        let staging = settings_dir.join(format!("{FILE_NAME}.new"));
        fs::write(&staging, format!("{}\n", self.word()))?;
        fs::rename(staging, settings_dir.join(FILE_NAME))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_choice_survives_and_anything_unreadable_means_standard() {
        let dir = std::env::temp_dir().join(format!("mntr-writes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(Writes::load(&dir), Writes::Standard);
        Writes::Strict.save(&dir).unwrap();
        assert_eq!(Writes::load(&dir), Writes::Strict);
        fs::write(dir.join(FILE_NAME), "turbo\n").unwrap();
        assert_eq!(Writes::load(&dir), Writes::Standard);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn modes_map_onto_durability() {
        assert_eq!(Writes::of(Writes::Standard.durability()), Writes::Standard);
        assert_eq!(Writes::of(Writes::Strict.durability()), Writes::Strict);
        assert_eq!(Writes::Strict.durability(), Durability::OnCommit);
    }
}
