pub mod guide;

use std::io::ErrorKind;
use std::process::Command;
use std::sync::OnceLock;

const PROTECTED: &str = "/Library/Application Support/com.apple.TCC/TCC.db";
pub const SETTINGS_PANE: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
pub const CHECK_FLAG: &str = "--check-access";
pub const HOW_TO_GRANT: &str = "open System Settings > Privacy & Security > Full Disk Access and turn on mntr-daemon";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Granted,
    Missing,
    Unknown,
}

impl Access {
    pub fn word(self) -> &'static str {
        match self {
            Access::Granted => "granted",
            Access::Missing => "missing",
            Access::Unknown => "unknown",
        }
    }

    pub fn exit_code(self) -> i32 {
        match self {
            Access::Granted => 0,
            Access::Missing => 3,
            Access::Unknown => 4,
        }
    }

    fn from_exit_code(code: Option<i32>) -> Self {
        match code {
            Some(0) => Access::Granted,
            Some(3) => Access::Missing,
            _ => Access::Unknown,
        }
    }

    pub fn parse(word: &str) -> Self {
        match word {
            "granted" => Access::Granted,
            "missing" => Access::Missing,
            _ => Access::Unknown,
        }
    }
}

const GRANTED_TO_NEW_PROCESSES: &str = "granted-to-new-processes";

fn pretended(fresh: bool) -> Option<Access> {
    static AT_START: OnceLock<String> = OnceLock::new();
    let path = std::env::var("MNTR_ACCESS_FILE").ok()?;
    let now = std::fs::read_to_string(path).unwrap_or_default().trim().to_string();
    let at_start = AT_START.get_or_init(|| now.clone());
    let seen = match now.as_str() {
        GRANTED_TO_NEW_PROCESSES if fresh || at_start == GRANTED_TO_NEW_PROCESSES => "granted",
        GRANTED_TO_NEW_PROCESSES => at_start.as_str(),
        _ => now.as_str(),
    };
    Some(Access::parse(seen))
}

pub fn pretending() -> bool {
    std::env::var_os("MNTR_ACCESS_FILE").is_some()
}

pub fn of_this_process() -> Access {
    if let Some(access) = pretended(false) {
        return access;
    }
    match std::fs::File::open(PROTECTED) {
        Ok(_) => Access::Granted,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => Access::Missing,
        Err(_) => Access::Unknown,
    }
}

pub fn of_a_fresh_process() -> Access {
    if let Some(access) = pretended(true) {
        return access;
    }
    let Ok(daemon) = std::env::current_exe() else { return Access::Unknown };
    Command::new(daemon).arg(CHECK_FLAG).status().map(|status| Access::from_exit_code(status.code())).unwrap_or(Access::Unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_exit_codes_round_trip() {
        for access in [Access::Granted, Access::Missing, Access::Unknown] {
            assert_eq!(Access::parse(access.word()), access);
            assert_eq!(Access::from_exit_code(Some(access.exit_code())), access);
        }
    }
}
