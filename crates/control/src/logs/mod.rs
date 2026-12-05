use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LIMIT_BYTES: u64 = 5 * 1024 * 1024;
pub const KEPT_FILES: usize = 3;

pub struct Log {
    path: PathBuf,
    limit: u64,
    kept: usize,
    lock: Mutex<()>,
}

impl Log {
    pub fn new(path: impl Into<PathBuf>, limit: u64, kept: usize) -> Self {
        Self { path: path.into(), limit, kept, lock: Mutex::new(()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn write(&self, message: &str) {
        let _guard = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        let line = format!("{} {}\n", timestamp(SystemTime::now()), message.replace('\n', " "));
        if let Err(e) = self.append(&line) {
            eprintln!("{line}mntr: log write to {} failed: {e}", self.path.display());
        }
    }

    fn append(&self, line: &str) -> io::Result<()> {
        let size = fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if size > 0 && size + line.len() as u64 > self.limit {
            self.rotate()?;
        }
        let mut file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        file.write_all(line.as_bytes())
    }

    fn rotate(&self) -> io::Result<()> {
        for generation in (1..self.kept).rev() {
            let older = rotated(&self.path, generation);
            if older.exists() {
                fs::rename(&older, rotated(&self.path, generation + 1))?;
            }
        }
        fs::rename(&self.path, rotated(&self.path, 1))
    }
}

pub fn rotated(path: &Path, generation: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{generation}"));
    PathBuf::from(name)
}

pub fn tail(path: &Path, lines: usize) -> io::Result<Vec<String>> {
    let mut collected: Vec<String> = Vec::new();
    for generation in 0..=KEPT_FILES {
        let file = if generation == 0 { path.to_path_buf() } else { rotated(path, generation) };
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let mut older: Vec<String> = text.lines().map(String::from).collect();
        older.extend(collected);
        collected = older;
        if collected.len() >= lines {
            break;
        }
    }
    let skip = collected.len().saturating_sub(lines);
    Ok(collected.split_off(skip))
}

#[repr(C)]
struct CalendarTime {
    second: i32,
    minute: i32,
    hour: i32,
    day: i32,
    month: i32,
    years_since_1900: i32,
    weekday: i32,
    yearday: i32,
    daylight_saving: i32,
    offset_seconds: std::ffi::c_long,
    zone: *const std::ffi::c_char,
}

unsafe extern "C" {
    fn localtime_r(clock: *const i64, result: *mut CalendarTime) -> *mut CalendarTime;
}

pub fn timestamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs() as i64;
    let mut local = std::mem::MaybeUninit::<CalendarTime>::uninit();
    if unsafe { localtime_r(&seconds, local.as_mut_ptr()) }.is_null() {
        return seconds.to_string();
    }
    let local = unsafe { local.assume_init() };
    let offset = local.offset_seconds;
    let sign = if offset < 0 { '-' } else { '+' };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {sign}{:02}{:02}",
        local.years_since_1900 + 1900,
        local.month + 1,
        local.day,
        local.hour,
        local.minute,
        local.second,
        since.subsec_millis(),
        offset.abs() / 3600,
        offset.abs() / 60 % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn timestamps_match_the_system_clock_formatter() {
        for seconds in [0u64, 951_782_400, 1_796_189_900, 1_710_054_000] {
            let expected = std::process::Command::new("/bin/date").args(["-r", &seconds.to_string(), "+%Y-%m-%d %H:%M:%S.250 %z"]).output().unwrap();
            assert_eq!(timestamp(UNIX_EPOCH + Duration::from_millis(seconds * 1000 + 250)), String::from_utf8_lossy(&expected.stdout).trim());
        }
    }

    #[test]
    fn rotates_past_the_limit_and_keeps_three_generations() {
        let dir = std::env::temp_dir().join(format!("mntr-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mntr.log");
        let log = Log::new(&path, 1_000, 3);
        for i in 0..200 {
            log.write(&format!("entry {i:04} {}", "x".repeat(40)));
        }
        assert!(fs::metadata(&path).unwrap().len() <= 1_000);
        for generation in 1..=3 {
            let size = fs::metadata(rotated(&path, generation)).unwrap().len();
            assert!(size <= 1_000 && size > 900, "generation {generation} holds {size} bytes");
        }
        assert!(!rotated(&path, 4).exists());
        let last = tail(&path, 30).unwrap();
        assert_eq!(last.len(), 30);
        assert!(last.last().unwrap().ends_with(&format!("entry 0199 {}", "x".repeat(40))));
        let numbers: Vec<u32> = last.iter().map(|l| l.split_whitespace().nth(4).unwrap().parse().unwrap()).collect();
        assert!(numbers.windows(2).all(|w| w[1] == w[0] + 1), "tail spans rotated files in order");
        fs::remove_dir_all(&dir).unwrap();
    }
}
