use std::path::PathBuf;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::disk::{Access, FileDevice, le16, le32, le64};

pub fn run(image: PathBuf, number: &str) -> Result<bool, Box<dyn std::error::Error>> {
    let number: u64 = number.parse()?;
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let record = volume.record(number)?;
    let b = record.bytes();
    println!(
        "usa_offset {:#x} usa_count {} lsn {:#x} sequence {} links {} first_attr {:#x} flags {:#x} used {} allocated {} base {:#x} next_instance {} number_field {}",
        le16(b, 4)?,
        le16(b, 6)?,
        le64(b, 8)?,
        le16(b, 0x10)?,
        le16(b, 0x12)?,
        le16(b, 0x14)?,
        le16(b, 0x16)?,
        le32(b, 0x18)?,
        le32(b, 0x1C)?,
        le64(b, 0x20)?,
        le16(b, 0x28)?,
        le32(b, 0x2C)?
    );
    for attribute in record.attributes() {
        let a = attribute?;
        let raw = a.bytes();
        let header: String = raw[..0x18.min(raw.len())].iter().map(|x| format!("{x:02x}")).collect();
        if a.is_resident() {
            println!(
                "  {:<24} len {:>4} resident value_len {:>4} value_off {:#x} indexed {} name_len {} name_off {:#x} flags {:#x} instance {}  [{header}]",
                a.kind().label(),
                raw.len(),
                le32(raw, 0x10)?,
                le16(raw, 0x14)?,
                raw[0x16],
                a.name_length(),
                le16(raw, 0x0A)?,
                a.flags(),
                a.instance()
            );
        } else {
            let nr = a.non_resident()?;
            println!(
                "  {:<24} len {:>4} non-resident vcn {}..{} pairs_off {:#x} cu {} alloc {} data {} init {} runs {} name_len {} name_off {:#x} flags {:#x} instance {}",
                a.kind().label(),
                raw.len(),
                nr.lowest_vcn,
                nr.highest_vcn,
                le16(raw, 0x20)?,
                nr.compression_unit,
                nr.allocated_size,
                nr.data_size,
                nr.initialized_size,
                nr.runs.len(),
                a.name_length(),
                le16(raw, 0x0A)?,
                a.flags(),
                a.instance()
            );
            let runs: Vec<String> = nr.runs.iter().take(4).map(|r| format!("{}@{:?}+{}", r.vcn, r.lcn, r.length)).collect();
            println!("      runs {}", runs.join(" "));
        }
        if a.kind() == ntfs::mft::AttributeType::INDEX_ROOT || (a.kind() == ntfs::mft::AttributeType::BITMAP && a.is_resident()) {
            let v = a.resident_value()?;
            let hex: String = v.iter().take(0x20).map(|x| format!("{x:02x}")).collect();
            println!("      header {hex}");
        }
        if a.kind() == ntfs::mft::AttributeType::STANDARD_INFORMATION || a.kind() == ntfs::mft::AttributeType::FILE_NAME {
            let v = a.resident_value()?;
            let hex: String = v.iter().take(0x42).map(|x| format!("{x:02x}")).collect();
            println!("      value[..0x42] {hex}");
        }
    }
    Ok(true)
}
