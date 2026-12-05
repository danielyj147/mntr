use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::config::Config;
use crate::disks;

const MOUNT_ATTEMPTS: u32 = 4;
const MOUNT_RETRY_GAP: Duration = Duration::from_millis(750);

pub fn mount_with_module(config: &Config, id: &str, label: &str, read_only: bool) -> Result<PathBuf, String> {
    let mut problem = String::new();
    for attempt in 1..=MOUNT_ATTEMPTS {
        match mount_once(config, id, label, read_only) {
            Ok(point) => return Ok(point),
            Err(said) => problem = format!("{said} (attempt {attempt} of {MOUNT_ATTEMPTS})"),
        }
        std::thread::sleep(MOUNT_RETRY_GAP);
    }
    Err(problem)
}

fn mount_once(config: &Config, id: &str, label: &str, read_only: bool) -> Result<PathBuf, String> {
    let point = unused_mount_point(&config.volumes_root, label);
    fs::create_dir_all(&point).map_err(|e| format!("cannot create {}: {e}", point.display()))?;
    let mut command = Command::new("/sbin/mount");
    command.args(["-F", "-t", &config.module]);
    if read_only {
        command.args(["-o", "rdonly"]);
    }
    let output = command.arg(format!("/dev/{id}")).arg(&point).output().map_err(|e| format!("mount: {e}"))?;
    let mounted = disks::mounted_at(&format!("/dev/{id}")).is_some_and(|m| m.path == point.to_string_lossy() && m.kind == config.module);
    if output.status.success() && mounted {
        return Ok(point);
    }
    let _ = fs::remove_dir(&point);
    let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if said.is_empty() { format!("mount -F -t {} exited with {}", config.module, output.status) } else { said })
}

pub fn mount_with_apple(id: &str) -> Result<(), String> {
    diskutil(&["mount", id])
}

pub fn unmount(id: &str) -> Result<(), String> {
    diskutil(&["unmount", id])
}

pub fn eject(id: &str) -> Result<(), String> {
    let whole = crate::disks::whole_disk_of(id).unwrap_or_else(|| id.to_string());
    diskutil(&["eject", &whole])?;
    match crate::disks::facts_of(id) {
        Ok(_) => Err(format!("diskutil reported {whole} ejected but it is still attached")),
        Err(_) => Ok(()),
    }
}

pub fn remove_mount_point(point: &Path) {
    if fs::read_dir(point).is_ok_and(|mut entries| entries.next().is_none()) {
        let _ = fs::remove_dir(point);
    }
}

pub fn flush_everything() {
    unsafe extern "C" {
        fn sync();
    }
    unsafe { sync() }
}

fn diskutil(arguments: &[&str]) -> Result<(), String> {
    let output = Command::new("/usr/sbin/diskutil").args(arguments).output().map_err(|e| format!("diskutil: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let said = format!("{} {}", String::from_utf8_lossy(&output.stdout).trim(), String::from_utf8_lossy(&output.stderr).trim());
    Err(said.trim().to_string())
}

pub fn unused_mount_point(root: &Path, label: &str) -> PathBuf {
    let name = match label.trim() {
        "" => "Untitled".to_string(),
        named => named.replace('/', ":"),
    };
    let mut candidate = root.join(&name);
    let mut suffix = 1;
    while candidate.exists() {
        candidate = root.join(format!("{name} {suffix}"));
        suffix += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mount_points_avoid_existing_names_and_slashes() {
        let root = std::env::temp_dir().join(format!("mntr-points-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Data")).unwrap();
        fs::create_dir_all(root.join("Data 1")).unwrap();
        assert_eq!(unused_mount_point(&root, "Data"), root.join("Data 2"));
        assert_eq!(unused_mount_point(&root, "a/b"), root.join("a:b"));
        assert_eq!(unused_mount_point(&root, "  "), root.join("Untitled"));
        fs::remove_dir_all(&root).unwrap();
    }
}
