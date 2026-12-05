use std::path::PathBuf;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::data::{Stream, StreamLayout, decode_runs, encode_runs};
use ntfs::disk::{Access, Disk, FileDevice, le16, protect_fixups};
use ntfs::mft::{AttributeType, FileRecord, well_known};

type Outcome = Result<bool, Box<dyn std::error::Error>>;

pub fn run(image: PathBuf, fault: &str) -> Outcome {
    let device = Arc::new(FileDevice::open(&image, Access::WriteImage)?);
    let volume = Volume::open(device)?;
    let description = match fault {
        "bitmap" => clear_bitmap_bit(&volume)?,
        "torn-record" => tear_record(&volume)?,
        "cross-link" => cross_link(&volume)?,
        "extension-cross-link" => extension_cross_link(&volume)?,
        "index-key" => corrupt_index_key(&volume)?,
        "stale-size" => stale_duplicated_size(&volume)?,
        "security-id" => edit_record(&volume, full_standard_information_record(&volume)?, "security id 0xBAD", |record| set_security_id(record, 0xBAD))?,
        "next-instance" => edit_first_user_record(&volume, "next instance 0", |record| record[0x28..0x2A].copy_from_slice(&[0, 0]))?,
        "link-count" => edit_first_user_record(&volume, "link count 7", |record| record[0x12..0x14].copy_from_slice(&[7, 0]))?,
        "list-instance" => edit_record(&volume, first_resident_list(&volume)?, "last list entry instance 0x7777", |record| {
            let (value, length) = list_value(record);
            let last = ntfs::attribute_list::spans(&record[value..value + length]).last().unwrap().0;
            record[value + last + 0x18..value + last + 0x1A].copy_from_slice(&0x7777u16.to_le_bytes());
        })?,
        "list-order" => edit_record(&volume, first_resident_list(&volume)?, "first two list entries swapped", |record| {
            let (value, _) = list_value(record);
            let (a, b) = (value, value + 0x20);
            let first: Vec<u8> = record[a..a + 0x20].to_vec();
            record.copy_within(b..b + 0x20, a);
            record[b..b + 0x20].copy_from_slice(&first);
        })?,
        other => return Err(format!("unknown fault {other}").into()),
    };
    volume.disk.flush()?;
    println!("injected: {description}");
    Ok(true)
}

fn user_files_with_runs(volume: &Volume) -> Result<Vec<(u64, StreamLayout)>, Box<dyn std::error::Error>> {
    let mut out = Vec::new();
    for number in well_known::FIRST_USER..volume.record_count() {
        let Ok(inode) = volume.inode(number) else { continue };
        if inode.is_directory() {
            continue;
        }
        if let Some(Stream::NonResident(layout)) = inode.stream(AttributeType::DATA, &[])?
            && layout.runs.len() == 1
            && layout.runs[0].lcn.is_some()
        {
            out.push((number, layout));
        }
    }
    Ok(out)
}

fn stream_disk_offset(volume: &Volume, layout: &StreamLayout, byte: u64) -> u64 {
    let cluster = volume.cluster_size() as u64;
    let vcn = byte / cluster;
    let run = layout.runs.iter().find(|r| vcn >= r.vcn && vcn < r.vcn + r.length).expect("byte mapped");
    (run.lcn.unwrap() + vcn - run.vcn) * cluster + byte % cluster
}

fn mft_layout(volume: &Volume) -> Result<StreamLayout, Box<dyn std::error::Error>> {
    match volume.inode(well_known::MFT)?.stream(AttributeType::DATA, &[])? {
        Some(Stream::NonResident(layout)) => Ok(layout),
        _ => Err("$MFT data not non-resident".into()),
    }
}

fn record_disk_offset(volume: &Volume, number: u64) -> Result<u64, Box<dyn std::error::Error>> {
    Ok(stream_disk_offset(volume, &mft_layout(volume)?, number * volume.record_size()))
}

fn clear_bitmap_bit(volume: &Volume) -> Result<String, Box<dyn std::error::Error>> {
    let (record, layout) = user_files_with_runs(volume)?.into_iter().next().ok_or("no candidate file")?;
    let lcn = layout.runs[0].lcn.unwrap();
    let bitmap = match volume.inode(well_known::BITMAP)?.stream(AttributeType::DATA, &[])? {
        Some(Stream::NonResident(l)) => l,
        _ => return Err("$Bitmap not non-resident".into()),
    };
    let offset = stream_disk_offset(volume, &bitmap, lcn / 8);
    let mut byte = [0u8; 1];
    volume.disk.read(offset, &mut byte)?;
    byte[0] &= !(1 << (lcn % 8));
    volume.disk.write(offset, &byte)?;
    Ok(format!("cleared $Bitmap bit for cluster {lcn} owned by record {record}"))
}

fn tear_record(volume: &Volume) -> Result<String, Box<dyn std::error::Error>> {
    let (record, _) = user_files_with_runs(volume)?.into_iter().next().ok_or("no candidate file")?;
    let offset = record_disk_offset(volume, record)? + 510;
    let mut tail = [0u8; 2];
    volume.disk.read(offset, &mut tail)?;
    tail[0] ^= 0xFF;
    volume.disk.write(offset, &tail)?;
    Ok(format!("tore sector 1 of record {record}"))
}

fn cross_link(volume: &Volume) -> Result<String, Box<dyn std::error::Error>> {
    let files = user_files_with_runs(volume)?;
    let donors = files.iter().skip(1).map(|(number, layout)| (format!("record {number}"), layout.runs[0].lcn.unwrap(), layout.runs[0].length)).collect();
    point_first_run_at(volume, &files[..1], donors)
}

fn extension_cross_link(volume: &Volume) -> Result<String, Box<dyn std::error::Error>> {
    let files = user_files_with_runs(volume)?;
    let mut donors = Vec::new();
    for number in well_known::FIRST_USER..volume.record_count() {
        let Ok(record) = volume.record(number) else { continue };
        if !record.in_use() || !record.is_extension() {
            continue;
        }
        for attribute in record.attributes().flatten() {
            if attribute.kind() != AttributeType::DATA || attribute.is_resident() {
                continue;
            }
            let Ok(piece) = attribute.non_resident() else { continue };
            for run in piece.runs.iter().filter(|r| r.lcn.is_some()) {
                donors.push((format!("live extension record {number} of record {}", record.base().record()), run.lcn.unwrap(), run.length));
            }
        }
    }
    point_first_run_at(volume, &files, donors)
}

fn point_first_run_at(volume: &Volume, victims: &[(u64, StreamLayout)], donors: Vec<(String, u64, u64)>) -> Result<String, Box<dyn std::error::Error>> {
    let compatible = |layout: &StreamLayout, lcn: u64, length: u64| {
        let mut moved = layout.runs.clone();
        moved[0].lcn = Some(lcn);
        encode_runs(&moved).len() == encode_runs(&layout.runs).len() && length >= layout.runs[0].length
    };
    let ((victim, _), (donor, donor_lcn, _)) = victims
        .iter()
        .take(2000)
        .find_map(|v| donors.iter().find(|&&(_, lcn, length)| lcn != v.1.runs[0].lcn.unwrap() && compatible(&v.1, lcn, length)).map(|d| (v, d.clone())))
        .ok_or("no donor with compatible runlist encoding")?;
    let offset = record_disk_offset(volume, *victim)?;
    let mut raw = vec![0u8; volume.record_size() as usize];
    volume.disk.read(offset, &mut raw)?;
    let mut record = FileRecord::parse(*victim, raw.clone())?.bytes().to_vec();
    let mut position = le16(&record, 0x14)? as usize;
    loop {
        let kind = u32::from_le_bytes(record[position..position + 4].try_into()?);
        let length = u32::from_le_bytes(record[position + 4..position + 8].try_into()?) as usize;
        let name_length = record[position + 9];
        if kind == AttributeType::DATA.0 && name_length == 0 && record[position + 8] == 1 {
            let pairs = position + le16(&record, position + 0x20)? as usize;
            let mut runs = decode_runs(&record[pairs..position + length], 0)?;
            runs[0].lcn = Some(donor_lcn);
            let encoded = encode_runs(&runs);
            record[pairs..pairs + encoded.len()].copy_from_slice(&encoded);
            break;
        }
        position += length;
    }
    protect_fixups(&mut record)?;
    volume.disk.write(offset, &record)?;
    Ok(format!("pointed record {victim}'s data at clusters owned by {donor}"))
}

fn edit_first_user_record(volume: &Volume, what: &str, edit: impl Fn(&mut Vec<u8>)) -> Result<String, Box<dyn std::error::Error>> {
    let (record, _) = user_files_with_runs(volume)?.into_iter().next().ok_or("no candidate file")?;
    edit_record(volume, record, what, edit)
}

fn full_standard_information_record(volume: &Volume) -> Result<u64, Box<dyn std::error::Error>> {
    for number in std::iter::once(well_known::ROOT).chain(well_known::FIRST_USER..volume.record_count()) {
        let Ok(inode) = volume.inode(number) else { continue };
        if inode.standard_information().is_ok_and(|si| si.security_id.is_some()) {
            return Ok(number);
        }
    }
    Err("no record with a version 3 $STANDARD_INFORMATION".into())
}

fn edit_record(volume: &Volume, record: u64, what: &str, edit: impl Fn(&mut Vec<u8>)) -> Result<String, Box<dyn std::error::Error>> {
    let offset = record_disk_offset(volume, record)?;
    let mut raw = vec![0u8; volume.record_size() as usize];
    volume.disk.read(offset, &mut raw)?;
    let mut bytes = FileRecord::parse(record, raw)?.bytes().to_vec();
    edit(&mut bytes);
    protect_fixups(&mut bytes)?;
    volume.disk.write(offset, &bytes)?;
    Ok(format!("set {what} in record {record}"))
}

fn set_security_id(record: &mut [u8], id: u32) {
    let first = le16(record, 0x14).unwrap() as usize;
    let value = first + le16(record, first + 0x14).unwrap() as usize;
    record[value + 0x34..value + 0x38].copy_from_slice(&id.to_le_bytes());
}

fn stale_duplicated_size(volume: &Volume) -> Result<String, Box<dyn std::error::Error>> {
    let root = volume.root()?;
    let i30: Vec<u16> = "$I30".encode_utf16().collect();
    let layout = match root.stream(AttributeType::INDEX_ALLOCATION, &i30)? {
        Some(Stream::NonResident(l)) => l,
        _ => return Err("root has no index allocation".into()),
    };
    let block_offset = stream_disk_offset(volume, &layout, 0);
    let mut block = vec![0u8; 4096];
    volume.disk.read(block_offset, &mut block)?;
    let needle: Vec<u8> = "file_".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let name_at = block.windows(needle.len()).position(|w| w == needle.as_slice()).ok_or("no file_ key in first block")?;
    let data_size_at = name_at - 0x42 + 0x30;
    if data_size_at % 512 >= 504 {
        return Err("data size lands on a fixup slot".into());
    }
    block[data_size_at] ^= 0x01;
    volume.disk.write(block_offset, &block)?;
    Ok("flipped the duplicated data size of one root index entry".into())
}

fn corrupt_index_key(volume: &Volume) -> Result<String, Box<dyn std::error::Error>> {
    let root = volume.root()?;
    let i30: Vec<u16> = "$I30".encode_utf16().collect();
    let layout = match root.stream(AttributeType::INDEX_ALLOCATION, &i30)? {
        Some(Stream::NonResident(l)) => l,
        _ => return Err("root has no index allocation".into()),
    };
    let disk: &Disk = &volume.disk;
    let block_offset = stream_disk_offset(volume, &layout, 0);
    let mut block = vec![0u8; 4096];
    disk.read(block_offset, &mut block)?;
    let needle: Vec<u8> = "file_".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let at = block.windows(needle.len()).position(|w| w == needle.as_slice()).ok_or("no file_ key in first block")?;
    let target = at + 2;
    if target % 512 >= 510 {
        return Err("key byte lands on a fixup slot".into());
    }
    block[target] = b'j';
    disk.write(block_offset, &block)?;
    Ok("renamed one root index key from file_* to fjle_* without touching its record".into())
}

fn first_resident_list(volume: &Volume) -> Result<u64, Box<dyn std::error::Error>> {
    for number in well_known::FIRST_USER..volume.record_count() {
        let Ok(record) = volume.record(number) else { continue };
        if !record.in_use() || record.is_extension() {
            continue;
        }
        if let Some(slot) = record.slot(AttributeType::ATTRIBUTE_LIST, &[])?
            && record.bytes()[slot.offset + 8] == 0
        {
            return Ok(number);
        }
    }
    Err("no record with a resident attribute list".into())
}

fn list_value(record: &[u8]) -> (usize, usize) {
    let mut offset = le16(record, 0x14).unwrap() as usize;
    while u32::from_le_bytes(record[offset..offset + 4].try_into().unwrap()) != AttributeType::ATTRIBUTE_LIST.0 {
        offset += u32::from_le_bytes(record[offset + 4..offset + 8].try_into().unwrap()) as usize;
    }
    let length = u32::from_le_bytes(record[offset + 0x10..offset + 0x14].try_into().unwrap()) as usize;
    (offset + le16(record, offset + 0x14).unwrap() as usize, length)
}
