use std::fs::OpenOptions;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ntfs::Volume;
use ntfs::disk::{Access, BlockDevice, FileDevice};
use ntfs::mft::{AttributeType, FileRecord, well_known};

const FIRST_USER_RECORD: u64 = 24;
const COPY_UNIT: u64 = 1024 * 1024;

pub fn run(device: PathBuf, image: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let started = Instant::now();
    let source = Arc::new(FileDevice::open(&device, Access::ReadOnly)?);
    let volume = Volume::open(source.clone())?;
    let cluster = volume.cluster_size() as u64;
    let total_size = volume.boot.total_sectors * volume.boot.bytes_per_sector as u64 + volume.boot.bytes_per_sector as u64;
    let output = OpenOptions::new().create_new(true).write(true).open(&image)?;
    output.set_len(total_size.min(source.size()))?;

    let mut extents: Vec<(u64, u64)> = Vec::new();
    let size = volume.record_size() as usize;
    let mut buf = vec![0u8; size * 4096];
    let mut first = 0u64;
    while first < volume.record_count() {
        let count = 4096.min((volume.record_count() - first) as usize);
        let read = volume.read_records(first, &mut buf[..count * size])?;
        for (i, raw) in buf[..read].chunks_exact(size).enumerate() {
            let number = first + i as u64;
            if FileRecord::is_blank(raw) {
                continue;
            }
            let Ok(record) = FileRecord::parse(number, raw.to_vec()) else { continue };
            if !record.in_use() {
                continue;
            }
            let owner = if record.is_extension() { record.base().record() } else { number };
            for attribute in record.attributes().flatten() {
                if attribute.is_resident() || owner == well_known::BAD_CLUSTERS {
                    continue;
                }
                if owner >= FIRST_USER_RECORD && attribute.kind() == AttributeType::DATA && attribute.name_length() == 0 {
                    continue;
                }
                let Ok(extent) = attribute.non_resident() else { continue };
                for run in extent.runs {
                    if let Some(lcn) = run.lcn {
                        extents.push((lcn * cluster, run.length * cluster));
                    }
                }
            }
        }
        first += count as u64;
    }
    let last_sector = volume.boot.total_sectors * volume.boot.bytes_per_sector as u64;
    extents.push((last_sector, volume.boot.bytes_per_sector as u64));
    extents.sort_unstable();

    let mut copied = 0u64;
    let mut chunk = vec![0u8; COPY_UNIT as usize];
    for (offset, length) in &extents {
        let mut done = 0;
        while done < *length {
            let take = COPY_UNIT.min(length - done) as usize;
            source.read_blocks(offset + done, &mut chunk[..take])?;
            output.write_all_at(&chunk[..take], offset + done)?;
            done += take as u64;
        }
        copied += length;
    }
    output.sync_all()?;
    println!("extents copied   {}", extents.len());
    println!("bytes copied     {copied}");
    println!("image size       {total_size}");
    println!("time             {:.1}s", started.elapsed().as_secs_f64());
    Ok(true)
}
