use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::disk::{Access, FileDevice};

use super::workloads::Expect;
use super::{Expectation, Harness, Outcome};

pub fn verify(harness: &mut Harness, expectation: &Expectation) -> Outcome<()> {
    let engine = engine(harness, expectation)?;
    println!("engine oracle           {engine} mismatches");
    let apple = apple(harness, expectation)?;
    println!("apple driver oracle     {apple} mismatches");
    let ntfs3g = ntfs3g(harness, expectation)?;
    println!("ntfs-3g oracle          {ntfs3g} mismatches");
    Ok(())
}

fn engine(harness: &mut Harness, expectation: &Expectation) -> Outcome<usize> {
    let volume = Volume::open(Arc::new(FileDevice::open(&harness.image, Access::ReadOnly)?))?;
    let mut mismatches = 0;
    for (path, expect) in expectation {
        let seen = match volume.resolve(path) {
            Ok(inode) if inode.is_directory() => Expect::Directory,
            Ok(inode) if matches!(expect, Expect::Sized(_)) => Expect::Sized(inode.stream(ntfs::mft::AttributeType::DATA, &[])?.map_or(0, |s| s.size())),
            Ok(inode) => {
                let size = inode.stream(ntfs::mft::AttributeType::DATA, &[])?.map_or(0, |s| s.size()) as usize;
                let mut content = vec![0u8; size];
                volume.read_data(&inode, &[], 0, &mut content)?;
                Expect::File(content)
            }
            Err(ntfs::Error::NotFound) => Expect::Absent,
            Err(e) => return Err(e.into()),
        };
        if &seen != expect {
            mismatches += 1;
            harness.fail(format!("engine sees {path} as {}", describe(&seen)));
        }
    }
    Ok(mismatches)
}

fn apple(harness: &mut Harness, expectation: &Expectation) -> Outcome<usize> {
    let attach = Command::new("diskutil").args(["image", "attach", "--readOnly", "--noMount"]).arg(&harness.image).output()?;
    let device = String::from_utf8_lossy(&attach.stdout).split_whitespace().next().unwrap_or_default().to_string();
    if !device.starts_with("/dev/disk") {
        harness.fail(format!("apple driver: attach failed: {}", String::from_utf8_lossy(&attach.stderr)));
        return Ok(0);
    }
    let mount = Command::new("diskutil").args(["mount", "readOnly", &device]).output()?;
    let info = Command::new("diskutil").args(["info", &device]).output()?;
    let mount_point = String::from_utf8_lossy(&info.stdout).lines().find_map(|l| l.trim().strip_prefix("Mount Point:").map(|m| m.trim().to_string())).unwrap_or_default();
    let mut mismatches = 0;
    if mount_point.is_empty() {
        harness.fail(format!("apple driver: mount failed: {}", String::from_utf8_lossy(&mount.stderr)));
    } else {
        for (path, expect) in expectation {
            let mac_path: Vec<String> = path.split('/').map(ntfs::interop::disk_to_mac).collect();
            let full = Path::new(&mount_point).join(mac_path.join("/"));
            let seen = match std::fs::metadata(&full) {
                Ok(m) if m.is_dir() => Expect::Directory,
                Ok(m) if matches!(expect, Expect::Sized(_)) => Expect::Sized(m.len()),
                Ok(_) => Expect::File(std::fs::read(&full)?),
                Err(_) => Expect::Absent,
            };
            if &seen != expect {
                mismatches += 1;
                harness.fail(format!("apple driver sees {path} as {}", describe(&seen)));
            }
        }
    }
    let _ = Command::new("diskutil").args(["unmount", &device]).output();
    let _ = Command::new("diskutil").args(["eject", &device]).output();
    Ok(mismatches)
}

fn ntfs3g(harness: &mut Harness, expectation: &Expectation) -> Outcome<usize> {
    let mut listings: HashMap<String, HashMap<String, (bool, u64)>> = HashMap::new();
    let mut mismatches = 0;
    for (path, expect) in expectation {
        let (parent, leaf) = match path.rsplit_once('/') {
            Some((p, l)) => (format!("/{p}"), l.to_string()),
            None => ("/".to_string(), path.clone()),
        };
        if !listings.contains_key(&parent) {
            let output = Command::new("ntfsls").args(["-f", "-l", "-F", "-p", &parent]).arg(&harness.image).output()?;
            let mut entries = HashMap::new();
            for line in String::from_utf8_lossy(&output.stdout).lines() {
                let Some(size) = line.split_whitespace().next().and_then(|f| f.parse::<u64>().ok()) else { continue };
                let name = after_fields(line, 5);
                match name.strip_suffix('/') {
                    Some(directory) => entries.insert(directory.to_string(), (true, size)),
                    None => entries.insert(name.to_string(), (false, size)),
                };
            }
            listings.insert(parent.clone(), entries);
        }
        let seen = match listings[&parent].get(&leaf) {
            Some((true, _)) => Expect::Directory,
            Some((false, size)) if matches!(expect, Expect::Sized(_)) => Expect::Sized(*size),
            Some((false, 0)) => Expect::File(Vec::new()),
            Some((false, _)) => Expect::File(Command::new("ntfscat").arg("-f").arg(&harness.image).arg(format!("/{path}")).output()?.stdout),
            None => Expect::Absent,
        };
        if &seen != expect {
            mismatches += 1;
            harness.fail(format!("ntfs-3g sees {path} as {}", describe(&seen)));
        }
    }
    Ok(mismatches)
}

fn after_fields(line: &str, fields: usize) -> &str {
    let mut rest = line;
    for _ in 0..fields {
        rest = rest.trim_start();
        rest = &rest[rest.find(' ').unwrap_or(rest.len())..];
    }
    rest.strip_prefix(' ').unwrap_or(rest)
}

fn describe(seen: &Expect) -> String {
    match seen {
        Expect::File(content) => format!("a file of {} bytes", content.len()),
        Expect::Sized(size) => format!("a file of {size} bytes (content not compared)"),
        Expect::Directory => "a directory".into(),
        Expect::Absent => "absent".into(),
    }
}
