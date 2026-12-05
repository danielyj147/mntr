use std::path::{Path, PathBuf};
use std::process::Command;

pub struct AppleMount {
    device: String,
    pub mount_point: PathBuf,
}

impl AppleMount {
    pub fn read_only(image: &Path) -> Result<Self, String> {
        let attach = Command::new("diskutil").args(["image", "attach", "--readOnly", "--noMount"]).arg(image).output().map_err(|e| e.to_string())?;
        let device = String::from_utf8_lossy(&attach.stdout).split_whitespace().next().unwrap_or_default().to_string();
        if !device.starts_with("/dev/disk") {
            return Err(format!("attach failed: {}", String::from_utf8_lossy(&attach.stderr)));
        }
        let mount = Command::new("diskutil").args(["mount", "readOnly", &device]).output().map_err(|e| e.to_string())?;
        let info = Command::new("diskutil").args(["info", &device]).output().map_err(|e| e.to_string())?;
        let mount_point = String::from_utf8_lossy(&info.stdout).lines().find_map(|l| l.trim().strip_prefix("Mount Point:").map(|m| m.trim().to_string())).unwrap_or_default();
        let attached = Self { device, mount_point: PathBuf::from(&mount_point) };
        if mount_point.is_empty() {
            return Err(format!("mount failed: {}", String::from_utf8_lossy(&mount.stderr)));
        }
        Ok(attached)
    }

    pub fn path(&self, disk_path: &str) -> PathBuf {
        let mac: Vec<String> = disk_path.split('/').map(ntfs::interop::disk_to_mac).collect();
        self.mount_point.join(mac.join("/"))
    }
}

impl Drop for AppleMount {
    fn drop(&mut self) {
        let _ = Command::new("diskutil").args(["unmount", &self.device]).output();
        let _ = Command::new("diskutil").args(["eject", &self.device]).output();
    }
}
