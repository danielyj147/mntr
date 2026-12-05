use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use mntr_fs::{Filesystem, Mode};
use ntfs::Volume;
use ntfs::data::Stream;
use ntfs::disk::{Access, FileDevice};
use ntfs::mft::AttributeType;

const WINDOW: u64 = 64 * 1024;
const MERGE_GAP: u64 = 256 * 1024;
const RECORD_NUMBER: u64 = 0x0000_FFFF_FFFF_FFFF;
const GIB: f64 = (1u64 << 30) as f64;

fn spans(mut extents: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    extents.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::new();
    for (offset, length) in extents {
        match merged.last_mut() {
            Some((_, stop)) if offset <= *stop + MERGE_GAP => *stop = (*stop).max(offset + length),
            _ => merged.push((offset, offset + length)),
        }
    }
    merged
}

fn describe(label: &str, extents: Vec<(u64, u64)>) {
    let windows: BTreeSet<u64> = extents.iter().flat_map(|&(o, l)| (o / WINDOW)..=((o + l - 1) / WINDOW)).collect();
    let merged = spans(extents.clone());
    let bytes: u64 = merged.iter().map(|(a, b)| b - a).sum();
    let (low, high) = (merged.first().map_or(0, |s| s.0), merged.last().map_or(0, |s| s.1));
    println!(
        "{label:<34} {:>7} extents  {:>6} distinct 64 KiB windows  {:>5} merged spans ({:.1} MiB)  spread {:.0}..{:.0} GiB",
        extents.len(),
        windows.len(),
        merged.len(),
        bytes as f64 / 1048576.0,
        low as f64 / GIB,
        high as f64 / GIB
    );
}

fn index_extents(volume: &Volume, record: u64) -> Vec<(u64, u64)> {
    let name: Vec<u16> = "$I30".encode_utf16().collect();
    let Ok(inode) = volume.inode(record) else { return Vec::new() };
    match inode.stream(AttributeType::INDEX_ALLOCATION, &name) {
        Ok(Some(Stream::NonResident(layout))) => layout.disk_extents(volume.cluster_size(), 0, layout.data_size).unwrap_or_default(),
        _ => Vec::new(),
    }
}

pub fn run(image: PathBuf, mount_root: PathBuf, folder: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::ReadOnly)?), Mode::ReadOnly)?;
    let mut directory = fs.root()?;
    for component in folder.strip_prefix(&mount_root)?.components() {
        directory = fs.lookup(directory, &component.as_os_str().to_string_lossy())?.id;
    }
    let (entries, _) = fs.read_directory_after(directory, None, usize::MAX)?;
    let mut folder_records = Vec::new();
    for entry in &entries {
        folder_records.extend(volume.record_extents(entry.id.0 & RECORD_NUMBER)?);
    }
    describe(&format!("folder: {} entries' records", entries.len()), folder_records);
    describe("folder: its index blocks", index_extents(&volume, directory.0 & RECORD_NUMBER));

    let Stream::NonResident(mft) = volume.mft_stream() else { return Err("resident $MFT".into()) };
    let total_records = mft.data_size / volume.record_size();
    describe(&format!("whole MFT ({total_records} slots)"), mft.disk_extents(volume.cluster_size(), 0, mft.data_size)?);
    let size = volume.record_size() as usize;
    let mut buf = vec![0u8; size * 1024];
    let (mut in_use_extents, mut directories, mut all_index) = (Vec::new(), Vec::new(), Vec::new());
    let mut first = 0;
    while first < total_records {
        let got = volume.read_records(first, &mut buf)?;
        if got == 0 {
            break;
        }
        for i in 0..got as u64 {
            let number = first + i;
            if let Ok(record) = volume.record(number)
                && record.in_use()
            {
                in_use_extents.extend(volume.record_extents(number)?);
                if record.is_directory() {
                    directories.push(number);
                }
            }
        }
        first += got as u64;
    }
    describe("records in use", in_use_extents);
    for number in &directories {
        all_index.extend(index_extents(&volume, *number));
    }
    describe(&format!("index blocks of all {} folders", directories.len()), all_index);
    Ok(true)
}
