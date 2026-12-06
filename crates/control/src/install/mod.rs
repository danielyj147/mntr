use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::disks::{self, Driver};
use crate::exports::{self, Record};
use crate::logs;

pub const LABEL: &str = "com.local.mntr";
pub const PLIST: &str = "/Library/LaunchDaemons/com.local.mntr.plist";
pub const LIBEXEC: &str = "/usr/local/libexec/mntr";
pub const COMMAND: &str = "/usr/local/bin/mntr";
pub const ERRORS: &str = "/var/log/mntr-daemon.err";
const STOP_DEADLINE: Duration = Duration::from_secs(90);

pub fn launchd_plist(daemon: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>StartOnMount</key>
	<true/>
	<key>ProcessType</key>
	<string>Adaptive</string>
	<key>ExitTimeOut</key>
	<integer>75</integer>
	<key>StandardErrorPath</key>
	<string>{ERRORS}</string>
</dict>
</plist>
"#,
        escape(&daemon.display().to_string())
    )
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn require_root(action: &str) -> Result<(), String> {
    match crate::owner::is_root() {
        true => Ok(()),
        false => Err(format!("{action} changes system files; run it as: sudo mntr {action}")),
    }
}

fn daemon_pid() -> Option<i32> {
    let output = Command::new("/bin/launchctl").args(["print", &format!("system/{LABEL}")]).output().ok()?;
    String::from_utf8_lossy(&output.stdout).lines().find_map(|line| line.trim().strip_prefix("pid = ")?.parse().ok())
}

fn has_exited(pid: i32) -> bool {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    unsafe { kill(pid, 0) != 0 }
}

fn stop_daemon() -> Result<Option<String>, String> {
    let pid = daemon_pid();
    if launchctl(&["bootout", &format!("system/{LABEL}")]).is_err() {
        return Ok(None);
    }
    let Some(pid) = pid else { return Ok(Some(format!("stopped {LABEL}"))) };
    let started = Instant::now();
    while !has_exited(pid) {
        if started.elapsed() > STOP_DEADLINE {
            return Err(format!("mntr-daemon (pid {pid}) did not stop within {} s; nothing was changed", STOP_DEADLINE.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Ok(Some(format!("stopped {LABEL} after {:.1} s", started.elapsed().as_secs_f64())))
}

fn unmount_leftovers(served: Vec<Record>) -> Vec<String> {
    let leftovers = served.into_iter().filter(|record| exports::nfs_mount_at(&record.mount_point, &record.token));
    leftovers
        .map(|record| {
            let point = record.mount_point.display();
            match Command::new("/sbin/umount").arg("-f").arg(&record.mount_point).status() {
                Ok(status) if status.success() => format!("unmounted {point}, which mntr-daemon left behind"),
                _ => format!("could not unmount {point}; run: sudo umount -f \"{point}\""),
            }
        })
        .collect()
}

pub fn restart_daemon() -> Result<(), String> {
    launchctl(&["kickstart", "-k", &format!("system/{LABEL}")])
}

fn launchctl(arguments: &[&str]) -> Result<(), String> {
    let output = Command::new("/bin/launchctl").args(arguments).output().map_err(|e| e.to_string())?;
    match output.status.success() {
        true => Ok(()),
        false => Err(format!("launchctl {}: {}", arguments.join(" "), String::from_utf8_lossy(&output.stderr).trim())),
    }
}

pub fn install(config: &Config) -> Result<Vec<String>, String> {
    require_root("install")?;
    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    let built = here.parent().ok_or("cannot locate the build directory")?;
    let served = exports::read_records(&config.exports_path());
    let mut said: Vec<String> = stop_daemon()?.into_iter().collect();
    said.extend(unmount_leftovers(served));
    fs::create_dir_all(LIBEXEC).map_err(|e| format!("{LIBEXEC}: {e}"))?;
    for binary in ["mntr", "mntr-daemon"] {
        let target = Path::new(LIBEXEC).join(binary);
        let staging = target.with_extension("new");
        fs::copy(built.join(binary), &staging).map_err(|e| format!("copy {binary}: {e}"))?;
        fs::rename(&staging, &target).map_err(|e| format!("install {binary}: {e}"))?;
        said.push(format!("installed {}", target.display()));
    }
    fs::create_dir_all("/usr/local/bin").map_err(|e| e.to_string())?;
    let _ = fs::remove_file(COMMAND);
    std::os::unix::fs::symlink(Path::new(LIBEXEC).join("mntr"), COMMAND).map_err(|e| format!("{COMMAND}: {e}"))?;
    said.push(format!("linked {COMMAND}"));
    fs::write(PLIST, launchd_plist(&Path::new(LIBEXEC).join("mntr-daemon"))).map_err(|e| format!("{PLIST}: {e}"))?;
    launchctl(&["bootstrap", "system", PLIST])?;
    said.push(format!("loaded {LABEL} from {PLIST}"));
    Ok(said)
}

pub fn wait_for_daemon(config: &Config) -> Result<(), String> {
    for _ in 0..100 {
        if crate::requests::daemon_is_running(config) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err("mntr-daemon did not start; see /var/log/mntr.log and /var/log/mntr-daemon.err".into())
}

pub fn uninstall(config: &Config) -> Result<Vec<String>, String> {
    require_root("uninstall")?;
    let served = exports::read_records(&config.exports_path());
    let mut said = vec![stop_daemon()?.unwrap_or_else(|| format!("{LABEL} was not running"))];
    said.extend(unmount_leftovers(served));
    let mut removed: Vec<PathBuf> = vec![PLIST.into(), COMMAND.into(), LIBEXEC.into(), config.state_dir.clone(), config.settings_dir.clone(), config.log_path.clone(), ERRORS.into()];
    removed.extend((1..=logs::KEPT_FILES).map(|g| logs::rotated(&config.log_path, g)));
    for path in removed {
        let outcome = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
        if outcome.is_ok() {
            said.push(format!("removed {}", path.display()));
        }
    }
    for disk in disks::claimed(config).unwrap_or_default() {
        match disk.driver {
            Driver::Unmounted => match Command::new("/usr/sbin/diskutil").args(["mount", &disk.id]).status() {
                Ok(status) if status.success() => said.push(format!("{} ({}) handed back to macOS", disk.id, disk.label)),
                _ => said.push(format!("{} ({}) could not be handed back to macOS; run: diskutil mount {}", disk.id, disk.label, disk.id)),
            },
            Driver::Mntr { .. } => said.push(format!("{} ({}) stays mounted by mntr until you eject it", disk.id, disk.label)),
            Driver::Apple { .. } => {}
        }
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plist;

    #[test]
    fn launchd_job_starts_on_mount_and_stays_alive() {
        let text = launchd_plist(Path::new("/usr/local/libexec/mntr/mntr-daemon"));
        let job = plist::parse(&text).unwrap();
        assert_eq!(job.text("Label"), Some(LABEL));
        assert_eq!(job.flag("StartOnMount"), Some(true));
        assert_eq!(job.flag("KeepAlive"), Some(true));
        assert_eq!(job.flag("RunAtLoad"), Some(true));
        assert_eq!(job.items("ProgramArguments").len(), 1);
        assert_eq!(job.integer("ExitTimeOut"), Some(75));
        let lint = Command::new("/usr/bin/plutil").arg("-lint").arg("-").stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
        use std::io::Write;
        lint.stdin.as_ref().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(lint.wait_with_output().unwrap().status.success(), "plutil accepts the job");
    }
}
