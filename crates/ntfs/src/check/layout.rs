use crate::Volume;
use crate::check::report::{Report, Severity};
use crate::data::Stream;
use crate::error::Result;
use crate::mft::{AttributeType, well_known};

pub fn verify(volume: &Volume, report: &mut Report) -> Result<()> {
    let mft = volume.inode(well_known::MFT)?;
    let Some(Stream::NonResident(data)) = mft.stream(AttributeType::DATA, &[])? else {
        report.add(Severity::Error, "mft layout", "$MFT data is not non-resident".into());
        return Ok(());
    };
    if data.data_size % volume.record_size() != 0 {
        report.add(Severity::Error, "mft layout", format!("$MFT size {} is not a whole number of records", data.data_size));
    }
    let records = data.data_size / volume.record_size();
    let bitmap = volume.read_stream(&mft, AttributeType::BITMAP, &[])?;
    if (bitmap.len() as u64) * 8 < records {
        report.add(Severity::Error, "mft layout", format!("$MFT bitmap covers {} of {records} records", bitmap.len() * 8));
    }
    let beyond = tail_bits(&bitmap, records);
    report.count("mft bitmap bits set beyond records", beyond.0);
    report.count("mft bitmap bits clear beyond records", beyond.1);
    if beyond.0 > 0 {
        report.add(Severity::Error, "mft layout", format!("{} $MFT bitmap bits set beyond the last record", beyond.0));
    }

    let clusters = volume.boot.total_clusters();
    let bitmap_file = volume.inode(well_known::BITMAP)?;
    let cluster_bitmap = volume.read_stream(&bitmap_file, AttributeType::DATA, &[])?;
    let beyond = tail_bits(&cluster_bitmap, clusters);
    report.count("cluster bitmap bits set beyond volume", beyond.0);
    report.count("cluster bitmap bits clear beyond volume", beyond.1);
    Ok(())
}

fn tail_bits(bytes: &[u8], from: u64) -> (u64, u64) {
    let total = bytes.len() as u64 * 8;
    let mut set = 0;
    for bit in from..total {
        if bytes[(bit / 8) as usize] & (1 << (bit % 8)) != 0 {
            set += 1;
        }
    }
    (set, total.saturating_sub(from) - set)
}
