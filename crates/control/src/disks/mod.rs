use std::process::Command;

use crate::config::Config;
use crate::plist::{self, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Driver {
    Mntr { writable: bool },
    Apple { writable: bool },
    Unmounted,
}

#[derive(Debug, Clone)]
pub struct Disk {
    pub id: String,
    pub node: String,
    pub label: String,
    pub size: u64,
    pub protocol: String,
    pub mount_point: Option<String>,
    pub driver: Driver,
}

impl Disk {
    pub fn is_disk_image(&self) -> bool {
        self.protocol == "Disk Image"
    }
}

pub fn claimed(config: &Config) -> Result<Vec<Disk>, String> {
    let list = diskutil(&["list", "-plist"])?;
    let mounted = mount_table()?;
    let mut found = Vec::new();
    for id in candidates(&list) {
        let info = diskutil(&["info", "-plist", &id])?;
        let node = info.text("DeviceNode").unwrap_or("").to_string();
        let entry = mounted.iter().find(|m| m.device == node);
        let kind = info.text("FilesystemType").unwrap_or("");
        let ours = entry.is_some_and(|m| m.kind == config.module);
        if !ours && !config.claimed_kinds.iter().any(|k| k == kind) {
            continue;
        }
        found.push(Disk {
            id,
            label: info.text("VolumeName").unwrap_or("").to_string(),
            size: info.integer("TotalSize").unwrap_or(0) as u64,
            protocol: info.text("BusProtocol").unwrap_or("").to_string(),
            mount_point: entry.map(|m| m.path.clone()),
            driver: entry.map_or(Driver::Unmounted, |m| m.driver(&config.module)),
            node,
        });
    }
    Ok(found)
}

pub fn find(config: &Config, name: &str) -> Result<Disk, String> {
    let wanted = name.trim_start_matches("/dev/");
    claimed(config)?.into_iter().find(|d| d.id == wanted || d.label == name || d.mount_point.as_deref() == Some(name)).ok_or_else(|| format!("no NTFS volume named {name}"))
}

pub fn whole_disk_of(id: &str) -> Option<String> {
    diskutil(&["info", "-plist", id]).ok()?.text("ParentWholeDisk").map(String::from)
}

pub struct Facts {
    pub label: String,
    pub kind: String,
    pub is_disk_image: bool,
}

pub fn facts_of(id: &str) -> Result<Facts, String> {
    let info = diskutil(&["info", "-plist", id])?;
    Ok(Facts { label: info.text("VolumeName").unwrap_or("").to_string(), kind: info.text("FilesystemType").unwrap_or("").to_string(), is_disk_image: info.text("BusProtocol") == Some("Disk Image") })
}

fn candidates(list: &Value) -> Vec<String> {
    let mut ids = Vec::new();
    for disk in list.items("AllDisksAndPartitions") {
        let partitions = disk.items("Partitions");
        if partitions.is_empty() && !disk.text("Content").is_some_and(|c| c.starts_with("Apple_") || c == "GUID_partition_scheme") {
            ids.extend(disk.text("DeviceIdentifier").map(String::from));
        }
        for partition in partitions {
            if matches!(partition.text("Content"), Some("Microsoft Basic Data" | "Windows_NTFS" | "DOS_FAT_32")) {
                ids.extend(partition.text("DeviceIdentifier").map(String::from));
            }
        }
    }
    ids
}

fn diskutil(arguments: &[&str]) -> Result<Value, String> {
    let output = Command::new("/usr/sbin/diskutil").args(arguments).output().map_err(|e| format!("diskutil: {e}"))?;
    if !output.status.success() {
        return Err(format!("diskutil {} failed: {}", arguments.join(" "), String::from_utf8_lossy(&output.stderr).trim()));
    }
    plist::parse(&String::from_utf8_lossy(&output.stdout))
}

pub struct Mounted {
    pub device: String,
    pub path: String,
    pub kind: String,
    pub options: Vec<String>,
}

impl Mounted {
    pub fn read_only(&self) -> bool {
        self.options.iter().any(|o| o == "read-only")
    }

    pub fn driver(&self, module: &str) -> Driver {
        match self.kind == module {
            true => Driver::Mntr { writable: !self.read_only() },
            false => Driver::Apple { writable: !self.read_only() },
        }
    }
}

pub fn mounted_at(device: &str) -> Option<Mounted> {
    mount_table().ok()?.into_iter().find(|m| m.device == device)
}

const MNT_RDONLY: u32 = 0x1;
const MNT_NOWAIT: i32 = 2;
const NAME_LENGTH: usize = 1024;

#[repr(C)]
struct StatFs {
    block_size: u32,
    io_size: i32,
    blocks: u64,
    free_blocks: u64,
    available_blocks: u64,
    files: u64,
    free_files: u64,
    fsid: [i32; 2],
    owner: u32,
    kind_number: u32,
    flags: u32,
    subtype: u32,
    kind: [u8; 16],
    mounted_on: [u8; NAME_LENGTH],
    mounted_from: [u8; NAME_LENGTH],
    flags_extended: u32,
    reserved: [u32; 7],
}

unsafe extern "C" {
    fn getfsstat(buffer: *mut StatFs, size: i32, mode: i32) -> i32;
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

pub fn mount_table() -> Result<Vec<Mounted>, String> {
    let count = unsafe { getfsstat(std::ptr::null_mut(), 0, MNT_NOWAIT) };
    if count < 0 {
        return Err(format!("getfsstat: {}", std::io::Error::last_os_error()));
    }
    let mut entries: Vec<StatFs> = Vec::with_capacity(count as usize + 8);
    let capacity = entries.capacity();
    let filled = unsafe { getfsstat(entries.as_mut_ptr(), (capacity * std::mem::size_of::<StatFs>()) as i32, MNT_NOWAIT) };
    if filled < 0 {
        return Err(format!("getfsstat: {}", std::io::Error::last_os_error()));
    }
    unsafe { entries.set_len(filled as usize) };
    Ok(entries.iter().map(mounted).collect())
}

fn mounted(entry: &StatFs) -> Mounted {
    let options = if entry.flags & MNT_RDONLY != 0 { vec!["read-only".to_string()] } else { Vec::new() };
    Mounted { device: text(&entry.mounted_from), path: text(&entry.mounted_on), kind: text(&entry.kind), options }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_mount_table_matches_the_mount_command() {
        let table = mount_table().unwrap();
        let root = table.iter().find(|m| m.path == "/").expect("root is mounted");
        assert_eq!(root.kind, "apfs");
        let listed = String::from_utf8(Command::new("/sbin/mount").output().unwrap().stdout).unwrap();
        for entry in &table {
            assert!(listed.contains(&format!("{} on {} ({}", entry.device, entry.path, entry.kind)), "{} missing from mount output", entry.path);
            assert_eq!(entry.read_only(), listed.lines().any(|l| l.starts_with(&format!("{} on {} (", entry.device, entry.path)) && l.contains("read-only")));
        }
    }
}
