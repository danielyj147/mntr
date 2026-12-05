use std::path::PathBuf;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::data::Stream;
use ntfs::directory::Node;
use ntfs::disk::{Access, FileDevice, apply_fixups, le32};
use ntfs::mft::{AttributeType, well_known};

pub fn run(image: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let i30: Vec<u16> = "$I30".encode_utf16().collect();
    let (mut roots, mut blocks, mut mismatches, mut unused) = (0, 0, 0, 0);
    for number in well_known::ROOT..volume.record_count() {
        let Ok(inode) = volume.inode(number) else { continue };
        let Some(root) = inode.find(AttributeType::INDEX_ROOT, &i30)?.first().map(|a| a.resident_value().map(<[u8]>::to_vec)) else { continue };
        let root = root?;
        let node = Node::parse(&root, 0x10)?;
        roots += 1;
        let ours_root = node.encode_root(&root);
        let mut theirs_root = root.clone();
        let root_end = 0x10 + le32(&root, 0x14)? as usize;
        zero_key_padding(&mut theirs_root[0x20..root_end]);
        if ours_root[..] != theirs_root[..root_end] || root_end != root.len() {
            mismatches += 1;
            println!("root of record {number}: {} (value {} bytes, node ends at {root_end})", explain(&theirs_root[0x20..root_end], &ours_root[0x20..]), root.len());
        }
        let Some(Stream::NonResident(layout)) = inode.stream(AttributeType::INDEX_ALLOCATION, &i30)? else { continue };
        let block_size = le32(&root, 0x08)? as usize;
        let bitmap = volume.read_stream(&inode, AttributeType::BITMAP, &i30)?;
        let count = layout.data_size as usize / block_size;
        let vcn_size = if block_size < volume.cluster_size() as usize { 512 } else { volume.cluster_size() as usize };
        for index in 0..count {
            if bitmap.get(index / 8).is_none_or(|b| b & (1 << (index % 8)) == 0) {
                unused += 1;
                continue;
            }
            let mut block = vec![0u8; block_size];
            Stream::NonResident(layout.clone()).read(&volume.disk, volume.cluster_size(), (index * block_size) as u64, &mut block)?;
            apply_fixups(&mut block, b"INDX")?;
            let vcn = (index * block_size / vcn_size) as u64;
            let node = Node::parse(&block, 0x18)?;
            let mut ours = node.encode_block(vcn, block_size)?;
            apply_fixups(&mut ours, b"INDX")?;
            blocks += 1;
            let theirs_start = 0x18 + le32(&block, 0x18)? as usize;
            let theirs_end = 0x18 + le32(&block, 0x1C)? as usize;
            let ours_start = 0x18 + le32(&ours, 0x18)? as usize;
            let ours_end = 0x18 + le32(&ours, 0x1C)? as usize;
            zero_key_padding(&mut block[theirs_start..theirs_end]);
            if block[theirs_start..theirs_end] != ours[ours_start..ours_end] || Node::parse(&ours, 0x18)? != node {
                mismatches += 1;
                if mismatches <= 6 {
                    println!("block {index} of record {number}: {}", explain(&block[theirs_start..theirs_end], &ours[ours_start..ours_end]));
                }
            }
        }
    }
    println!("roots re-encoded       {roots}");
    println!("blocks re-encoded      {blocks}");
    println!("unused blocks skipped  {unused}");
    println!("mismatches             {mismatches}");
    Ok(mismatches == 0)
}

fn explain(theirs: &[u8], ours: &[u8]) -> String {
    if theirs.len() != ours.len() {
        return format!("length {} vs ours {}", theirs.len(), ours.len());
    }
    let mut at = 0;
    while at < theirs.len() {
        let length = u16::from_le_bytes([theirs[at + 8], theirs[at + 9]]) as usize;
        let key = u16::from_le_bytes([theirs[at + 10], theirs[at + 11]]) as usize;
        if let Some(offset) = (0..length).find(|&i| theirs[at + i] != ours[at + i]) {
            let region = match offset {
                0..=7 => "data",
                8..=15 => "entry header",
                o if o < 16 + key => "key",
                o if o < (16 + key).next_multiple_of(8) => "key padding",
                _ => "child vcn",
            };
            return format!("entry at {at} (len {length}, key {key}) differs at +{offset} in {region}: theirs {:#04x} ours {:#04x}", theirs[at + offset], ours[at + offset]);
        }
        at += length;
    }
    "no difference found".into()
}

fn zero_key_padding(entries: &mut [u8]) {
    let mut at = 0;
    while at + 16 <= entries.len() {
        let length = u16::from_le_bytes([entries[at + 8], entries[at + 9]]) as usize;
        let key = u16::from_le_bytes([entries[at + 10], entries[at + 11]]) as usize;
        let flags = u16::from_le_bytes([entries[at + 12], entries[at + 13]]);
        if length == 0 {
            return;
        }
        let padded = (16 + key).next_multiple_of(8);
        entries[at + 16 + key..at + padded].fill(0);
        if flags & 2 != 0 {
            entries[at..at + 8].fill(0);
            entries[at + 14..at + 16].fill(0);
            return;
        }
        entries[at + 14..at + 16].fill(0);
        at += length;
    }
}
