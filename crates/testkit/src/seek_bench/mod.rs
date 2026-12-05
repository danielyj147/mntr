use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ntfs::Volume;
use ntfs::data::Stream;
use ntfs::disk::{Access, BlockDevice, FileDevice};
use ntfs::mft::AttributeType;

const BLOCK: u64 = 4096;

fn index_blocks(volume: &Volume) -> Result<Vec<u64>, Box<dyn std::error::Error>> {
    let name: Vec<u16> = "$I30".encode_utf16().collect();
    let Stream::NonResident(mft) = volume.mft_stream() else { return Err("resident $MFT".into()) };
    let mut blocks = Vec::new();
    for number in 0..mft.data_size / volume.record_size() {
        let Ok(record) = volume.record(number) else { continue };
        if !record.in_use() || !record.is_directory() {
            continue;
        }
        let Ok(inode) = volume.inode(number) else { continue };
        if let Ok(Some(Stream::NonResident(layout))) = inode.stream(AttributeType::INDEX_ALLOCATION, &name) {
            for (offset, length) in layout.disk_extents(volume.cluster_size(), 0, layout.data_size)? {
                blocks.extend((0..length / BLOCK).map(|i| offset + i * BLOCK));
            }
        }
    }
    Ok(blocks)
}

fn shuffle(items: &mut [u64], mut seed: u64) {
    for i in (1..items.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        items.swap(i, (seed % (i as u64 + 1)) as usize);
    }
}

fn read_all(device: &Arc<FileDevice>, blocks: &[u64], threads: usize) -> f64 {
    let started = Instant::now();
    let next = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let (device, next) = (device.clone(), next.clone());
            scope.spawn(move || {
                let mut buf = vec![0u8; BLOCK as usize];
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(&offset) = blocks.get(i) else { break };
                    let _ = device.read_blocks(offset, &mut buf);
                }
            });
        }
    });
    started.elapsed().as_secs_f64()
}

pub fn run(device: PathBuf, image: PathBuf, per_strategy: usize) -> Result<bool, Box<dyn std::error::Error>> {
    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let mut blocks = index_blocks(&volume)?;
    blocks.sort_unstable();
    blocks.dedup();
    shuffle(&mut blocks, 0x9e37_79b9_7f4a_7c15);
    println!("{} index blocks on the volume; {per_strategy} distinct blocks per strategy", blocks.len());
    let device = Arc::new(FileDevice::open(&device, Access::ReadOnly)?);
    let strategies: [(&str, bool, usize); 5] = [
        ("random order, 1 at a time", false, 1),
        ("sorted by position, 1 at a time", true, 1),
        ("random order, 4 in flight", false, 4),
        ("random order, 16 in flight", false, 16),
        ("random order, 64 in flight", false, 64),
    ];
    for (round, (label, sorted, threads)) in strategies.iter().enumerate() {
        let Some(chunk) = blocks.get(round * per_strategy..(round + 1) * per_strategy) else { break };
        let mut chunk = chunk.to_vec();
        if *sorted {
            chunk.sort_unstable();
        }
        let seconds = read_all(&device, &chunk, *threads);
        println!("{label:<34} {seconds:>6.2} s  {:>6.1} ms per block", seconds * 1000.0 / chunk.len() as f64);
    }
    Ok(true)
}
