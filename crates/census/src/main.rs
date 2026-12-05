use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ntfs::directory::{FileName, Namespace};
use ntfs::disk::{Access, FileDevice};
use ntfs::mft::{AttributeType, FileRecord};
use ntfs::{Result, Volume};

#[derive(Default)]
struct Census {
    records_scanned: u64,
    blank: u64,
    not_in_use: u64,
    unreadable: Vec<String>,
    base_records: u64,
    extension_records: u64,
    directories: u64,
    files: u64,
    with_attribute_list: u64,
    resident_data: u64,
    non_resident_data: u64,
    compressed: u64,
    sparse: u64,
    encrypted: u64,
    named_streams: BTreeMap<String, u64>,
    reparse_tags: BTreeMap<u32, u64>,
    hard_linked: u64,
    dos_names: u64,
    posix_names: u64,
    extended_attributes: u64,
    ea_names: std::collections::BTreeMap<String, u64>,
    directories_with_attribute_list: u64,
    list_facts: std::collections::BTreeMap<&'static str, u64>,
    directory_list_space: Vec<String>,
    directory_list_layout: std::collections::BTreeMap<String, u64>,
    logged_utility_streams: u64,
    max_runs: (usize, u64),
    max_extensions: (usize, u64),
    total_data_bytes: u128,
    attribute_errors: Vec<String>,
}

type StreamKey = (u32, Vec<u16>);
type Piece = (u64, ntfs::mft::NonResident, usize);

fn main() {
    let mut args = std::env::args().skip(1);
    let device = PathBuf::from(args.next().expect("usage: mntr-census <device> [tree]"));
    let mode = args.next().unwrap_or_default();
    if let Err(e) = run(device, &mode) {
        eprintln!("census failed: {e}");
        std::process::exit(1);
    }
}

fn run(device: PathBuf, mode: &str) -> Result<()> {
    let started = Instant::now();
    let volume = Volume::open(Arc::new(FileDevice::open(&device, Access::ReadOnly)?))?;
    let boot = &volume.boot;
    println!("device            {}", device.display());
    println!("cluster size      {}", boot.cluster_size);
    println!("record size       {}", boot.record_size);
    println!("index block size  {}", boot.index_block_size);
    println!("volume size       {} bytes", boot.volume_size());
    println!("mft records       {}", volume.record_count());
    let health = volume.health()?;
    println!("label             {:?}", health.label);
    println!("ntfs version      {}.{}", health.version.0, health.version.1);
    println!("dirty flag        {}", health.dirty);
    println!("journal           {:?}", health.journal);
    println!("hibernation       {:?}", health.hibernation);
    println!("writable          {:?}", health.writable());

    let census = scan(&volume)?;
    report(&census);
    println!("scan time         {:.1}s", started.elapsed().as_secs_f64());

    if mode == "check" {
        let started = Instant::now();
        let report = ntfs::check::check(&volume)?;
        print!("{report}");
        let mut planned: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
        for finding in &report.findings {
            let kind = finding.repair.as_ref().map(|r| format!("{r:?}").split([' ', '{']).next().unwrap_or_default().to_string());
            *planned.entry(format!("{:?} {} -> {}", finding.severity, finding.check, kind.unwrap_or_else(|| "none".into()))).or_default() += 1;
        }
        for (line, count) in planned {
            println!("planned repair    {count:>6}  {line}");
        }
        println!("check verdict     {}", if report.is_clean() { "CLEAN" } else { "ERRORS" });
        println!("check time        {:.1}s", started.elapsed().as_secs_f64());
    }
    if mode == "free" {
        free_extents(&volume)?;
    }
    if mode == "split" {
        split_layouts(&volume)?;
    }
    if let Some(numbers) = mode.strip_prefix("layout:") {
        for number in numbers.split(',').filter_map(|n| n.parse().ok()) {
            record_layout(&volume, number)?;
        }
    }
    if mode == "indexalloc" {
        index_allocation_shapes(&volume)?;
    }
    if mode == "sizes" {
        mapped_versus_allocated(&volume)?;
    }
    if mode == "tree" {
        let started = Instant::now();
        let (dirs, files, bytes, errors) = walk(&volume)?;
        println!("tree              {dirs} directories, {files} files, {bytes} bytes");
        println!("tree errors       {}", errors.len());
        for e in errors.iter().take(20) {
            println!("  {e}");
        }
        println!("tree time         {:.1}s", started.elapsed().as_secs_f64());
    }
    Ok(())
}

fn scan(volume: &Volume) -> Result<Census> {
    let mut census = Census::default();
    let record_size = volume.record_size() as usize;
    let batch = 4096usize;
    let total = volume.record_count();
    let mut buf = vec![0u8; record_size * batch];
    let mut first = 0u64;
    while first < total {
        let count = batch.min((total - first) as usize);
        let read = volume.read_records(first, &mut buf[..count * record_size])?;
        for (i, raw) in buf[..read].chunks_exact(record_size).enumerate() {
            let number = first + i as u64;
            census.records_scanned += 1;
            if FileRecord::is_blank(raw) {
                census.blank += 1;
                continue;
            }
            match FileRecord::parse(number, raw.to_vec()) {
                Ok(record) => classify(volume, &record, &mut census),
                Err(e) => census.unreadable.push(format!("record {number}: {e}")),
            }
        }
        first += count as u64;
    }
    Ok(census)
}

fn classify(volume: &Volume, record: &FileRecord, census: &mut Census) {
    if !record.in_use() {
        census.not_in_use += 1;
        return;
    }
    if record.is_extension() {
        census.extension_records += 1;
        return;
    }
    census.base_records += 1;
    if record.is_directory() {
        census.directories += 1;
    } else {
        census.files += 1;
    }
    let inode = match volume.inode(record.number) {
        Ok(inode) => inode,
        Err(e) => {
            census.attribute_errors.push(format!("record {}: {e}", record.number));
            return;
        }
    };
    if !inode.extensions.is_empty() {
        census.with_attribute_list += 1;
        survey_list(volume, &inode, census);
        if inode.is_directory() {
            census.directories_with_attribute_list += 1;
            let root_home = inode.records().find(|r| r.attributes().flatten().any(|a| a.kind() == AttributeType::INDEX_ROOT)).map(|r| r.number);
            let has_allocation = inode.records().any(|r| r.attributes().flatten().any(|a| a.kind() == AttributeType::INDEX_ALLOCATION));
            census.directory_list_space.push(format!(
                "record {:>7} base free {:>4} root in {} root-home free {:>4} allocation {}",
                record.number,
                inode.base.free_bytes(),
                if root_home == Some(inode.base.number) { "base" } else { "ext " },
                root_home.and_then(|n| inode.records().find(|r| r.number == n)).map_or(0, |r| r.free_bytes()),
                if has_allocation { "yes" } else { "no" }
            ));
            for (place, records) in [("base", vec![&inode.base]), ("extension", inode.extensions.iter().collect())] {
                for record in records {
                    {
                        for a in record.attributes().flatten() {
                            let shape = if a.is_resident() {
                                "resident".to_string()
                            } else {
                                let runs = a.non_resident().map(|n| n.runs.len()).unwrap_or(0);
                                format!(
                                    "non-resident {} runs",
                                    match runs {
                                        0..=4 => "<=4",
                                        5..=50 => "5-50",
                                        _ => ">50",
                                    }
                                )
                            };
                            *census.directory_list_layout.entry(format!("{place:<9} {:<22} {shape}", a.kind().label())).or_default() += 1;
                        }
                    }
                }
            }
        }
        if inode.extensions.len() > census.max_extensions.0 {
            census.max_extensions = (inode.extensions.len(), record.number);
        }
    }
    let attributes = match inode.attributes() {
        Ok(a) => a,
        Err(e) => {
            census.attribute_errors.push(format!("record {}: {e}", record.number));
            return;
        }
    };
    let mut names = 0;
    for attribute in &attributes {
        match attribute.kind() {
            AttributeType::DATA => {
                let stream_name = attribute.name();
                if !stream_name.is_empty() {
                    *census.named_streams.entry(stream_name).or_default() += 1;
                } else if attribute.is_resident() || attribute.non_resident().map(|n| n.lowest_vcn == 0).unwrap_or(false) {
                    census.total_data_bytes += attribute.value_size() as u128;
                }
                if attribute.is_resident() {
                    census.resident_data += 1;
                } else {
                    census.non_resident_data += 1;
                    match attribute.non_resident() {
                        Ok(nr) if nr.runs.len() > census.max_runs.0 => census.max_runs = (nr.runs.len(), record.number),
                        Ok(_) => {}
                        Err(e) => census.attribute_errors.push(format!("record {}: {e}", record.number)),
                    }
                }
                if attribute.is_compressed() {
                    census.compressed += 1;
                }
                if attribute.is_sparse() {
                    census.sparse += 1;
                }
                if attribute.is_encrypted() {
                    census.encrypted += 1;
                }
            }
            AttributeType::FILE_NAME => match attribute.resident_value().and_then(FileName::parse) {
                Ok(name) => {
                    if name.namespace != Namespace::Dos {
                        names += 1;
                    }
                    if matches!(name.namespace, Namespace::Dos | Namespace::Win32AndDos) {
                        census.dos_names += 1;
                    }
                    if name.namespace == Namespace::Posix {
                        census.posix_names += 1;
                    }
                }
                Err(e) => census.attribute_errors.push(format!("record {}: {e}", record.number)),
            },
            AttributeType::REPARSE_POINT => {
                let tag = attribute.resident_value().ok().and_then(|v| v.get(0..4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))).unwrap_or(0);
                *census.reparse_tags.entry(tag).or_default() += 1;
            }
            AttributeType::EA_INFORMATION => census.extended_attributes += 1,
            AttributeType::EA => {
                census.extended_attributes += 1;
                let value = volume.read_stream(&inode, AttributeType::EA, &[]);
                if let Ok(value) = value {
                    let mut at = 0usize;
                    while at + 8 <= value.len() {
                        let next = u32::from_le_bytes(value[at..at + 4].try_into().unwrap()) as usize;
                        let name_length = value[at + 5] as usize;
                        let value_length = u16::from_le_bytes([value[at + 6], value[at + 7]]) as usize;
                        let name = String::from_utf8_lossy(&value[(at + 8).min(value.len())..(at + 8 + name_length).min(value.len())]).to_string();
                        *census.ea_names.entry(format!("{name} ({value_length} bytes)")).or_default() += 1;
                        if next == 0 {
                            break;
                        }
                        at += next;
                    }
                }
            }
            AttributeType::LOGGED_UTILITY_STREAM => census.logged_utility_streams += 1,
            _ => {}
        }
    }
    if names > 1 {
        census.hard_linked += 1;
    }
}

fn report(c: &Census) {
    println!("records scanned   {}", c.records_scanned);
    println!("  blank           {}", c.blank);
    println!("  not in use      {}", c.not_in_use);
    println!("  unreadable      {}", c.unreadable.len());
    for e in c.unreadable.iter().take(10) {
        println!("    {e}");
    }
    println!("  base records    {} ({} directories, {} files)", c.base_records, c.directories, c.files);
    println!("  extension recs  {}", c.extension_records);
    println!("attribute lists   {} (max {} extensions in record {})", c.with_attribute_list, c.max_extensions.0, c.max_extensions.1);
    println!("data resident     {}", c.resident_data);
    println!("data non-resident {} (max {} runs in record {})", c.non_resident_data, c.max_runs.0, c.max_runs.1);
    println!("compressed        {}", c.compressed);
    println!("sparse            {}", c.sparse);
    println!("encrypted         {}", c.encrypted);
    println!("hard-linked       {}", c.hard_linked);
    println!("dos 8.3 names     {}", c.dos_names);
    println!("posix names       {}", c.posix_names);
    println!("dirs w/ attr list {}", c.directories_with_attribute_list);
    for line in &c.directory_list_space {
        println!("  space  {line}");
    }
    for (fact, count) in &c.list_facts {
        println!("  list {count:>6}  {fact}");
    }
    for (layout, count) in &c.directory_list_layout {
        println!("  {count:>6}  {layout}");
    }
    println!("EA attributes     {}", c.extended_attributes);
    let mut names: Vec<_> = c.ea_names.iter().collect();
    names.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
    for (name, count) in names.iter().take(15) {
        println!("  ea {count:>8}  {name}");
    }
    println!("logged utility    {}", c.logged_utility_streams);
    println!("unnamed data sum  {} bytes", c.total_data_bytes);
    println!("named streams     {}", c.named_streams.values().sum::<u64>());
    let mut streams: Vec<_> = c.named_streams.iter().collect();
    streams.sort_by(|a, b| b.1.cmp(a.1));
    for (name, count) in streams.iter().take(10) {
        println!("  {count:>8}  {name}");
    }
    println!("reparse points    {}", c.reparse_tags.values().sum::<u64>());
    for (tag, count) in &c.reparse_tags {
        println!("  {count:>8}  tag {tag:#010x}");
    }
    println!("attribute errors  {}", c.attribute_errors.len());
    for e in c.attribute_errors.iter().take(20) {
        println!("    {e}");
    }
}

fn walk(volume: &Volume) -> Result<(u64, u64, u128, Vec<String>)> {
    let mut stack = vec![volume.root()?.reference()];
    let mut seen = std::collections::HashSet::new();
    let (mut dirs, mut files, mut bytes) = (0u64, 0u64, 0u128);
    let mut errors = Vec::new();
    while let Some(reference) = stack.pop() {
        if !seen.insert(reference.record()) {
            continue;
        }
        let inode = match volume.inode_by_reference(reference) {
            Ok(i) => i,
            Err(e) => {
                errors.push(format!("directory record {}: {e}", reference.record()));
                continue;
            }
        };
        dirs += 1;
        let entries = match volume.list(&inode) {
            Ok(e) => e,
            Err(e) => {
                errors.push(format!("directory record {}: {e}", reference.record()));
                continue;
            }
        };
        for entry in entries {
            if entry.file_name.namespace == Namespace::Dos {
                continue;
            }
            if entry.file_name.parent.record() != reference.record() {
                errors.push(format!("directory record {}: entry record {} names parent {}", reference.record(), entry.reference.record(), entry.file_name.parent.record()));
            }
            if entry.reference.record() < 16 && reference.record() == 5 {
                continue;
            }
            if is_directory_entry(&entry.file_name) {
                stack.push(entry.reference);
            } else {
                files += 1;
                bytes += entry.file_name.data_size as u128;
            }
        }
    }
    Ok((dirs, files, bytes, errors))
}

fn is_directory_entry(name: &FileName) -> bool {
    name.attributes & 0x1000_0000 != 0
}

fn survey_list(volume: &Volume, inode: &ntfs::volume::Inode, census: &mut Census) {
    let Ok(value) = volume.read_stream(inode, AttributeType::ATTRIBUTE_LIST, &[]) else {
        *census.list_facts.entry("unreadable list").or_default() += 1;
        return;
    };
    let Ok(entries) = ntfs::mft::parse_attribute_list(&value) else {
        *census.list_facts.entry("unparsable list").or_default() += 1;
        return;
    };
    let spans = ntfs::attribute_list::spans(&value);
    let mut reinserted_in_place = true;
    for (i, entry) in entries.iter().enumerate() {
        let (start, end) = spans[i];
        let mut without = value.clone();
        without.drain(start..end);
        let at = ntfs::attribute_list::insertion_offset(&without, &volume.upcase, entry).unwrap_or(usize::MAX);
        let same_key_follows = entries.get(i + 1).is_some_and(|next| ntfs::attribute_list::order(&volume.upcase, next, entry).is_eq());
        reinserted_in_place &= at == start || same_key_follows;
        without.splice(at.min(without.len())..at.min(without.len()), value[start..end].iter().copied());
        if !same_key_follows && without != value {
            reinserted_in_place = false;
        }
    }
    *census.list_facts.entry(if reinserted_in_place { "every entry re-inserts at its own spot" } else { "an entry re-inserts elsewhere" }).or_default() += 1;
    let keys: Vec<_> = entries.iter().map(|e| (e.kind.0, e.name.clone(), e.lowest_vcn)).collect();
    let mut sorted = keys.clone();
    sorted.sort();
    *census.list_facts.entry(if keys == sorted { "sorted by (type, raw name, vcn)" } else { "not sorted by (type, raw name, vcn)" }).or_default() += 1;
    let mut by_instance = keys.clone();
    by_instance.sort_by_key(|k| (k.0, k.1.iter().map(|&u| volume.upcase.upcase(u)).collect::<Vec<_>>(), k.2));
    if keys != sorted && keys == by_instance {
        *census.list_facts.entry("sorted by (type, upcased name, vcn)").or_default() += 1;
    }
    let mut every_listed = true;
    let mut base_listed = 0;
    for record in inode.records() {
        for attribute in record.attributes().flatten() {
            if attribute.kind() == AttributeType::ATTRIBUTE_LIST {
                continue;
            }
            let listed = entries.iter().any(|e| e.record.record() == record.number && e.instance == attribute.instance() && e.kind == attribute.kind());
            every_listed &= listed;
            if listed && record.number == inode.base.number {
                base_listed += 1;
            }
        }
    }
    *census.list_facts.entry(if every_listed { "every attribute listed" } else { "some attribute unlisted" }).or_default() += 1;
    if base_listed > 0 {
        *census.list_facts.entry("lists base attributes").or_default() += 1;
    }
    let resolved = entries.iter().all(|e| {
        inode.records().any(|r| {
            r.number == e.record.record() && r.sequence() == e.record.sequence() && r.attributes().flatten().any(|a| a.instance() == e.instance && a.kind() == e.kind && a.name_units() == e.name)
        })
    });
    *census.list_facts.entry(if resolved { "every entry resolves" } else { "dangling entry" }).or_default() += 1;
    let lengths_ok = list_entry_lengths(&value).iter().all(|&(length, name_length, name_offset)| name_offset == 0x1A && length == (0x1A + 2 * name_length).next_multiple_of(8));
    *census.list_facts.entry(if lengths_ok { "entry len = align8(0x1A+name), name at 0x1A" } else { "other entry layout" }).or_default() += 1;
}

fn list_entry_lengths(value: &[u8]) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 0x1A <= value.len() {
        let length = u16::from_le_bytes([value[at + 4], value[at + 5]]) as usize;
        if length == 0 {
            break;
        }
        out.push((length, value[at + 6] as usize, value[at + 7] as usize));
        at += length;
    }
    out
}

fn free_extents(volume: &Volume) -> Result<()> {
    let bitmap = volume.inode(ntfs::mft::well_known::BITMAP)?;
    let raw = volume.read_stream(&bitmap, AttributeType::DATA, &[])?;
    let total = volume.boot.total_clusters();
    let mut runs: Vec<u64> = Vec::new();
    let mut current = 0u64;
    for cluster in 0..total {
        let used = raw[(cluster / 8) as usize] & (1 << (cluster % 8)) != 0;
        if used {
            if current > 0 {
                runs.push(current);
                current = 0;
            }
        } else {
            current += 1;
        }
    }
    if current > 0 {
        runs.push(current);
    }
    runs.sort_unstable_by(|a, b| b.cmp(a));
    let free: u64 = runs.iter().sum();
    let cluster = volume.cluster_size() as u64;
    println!("free clusters     {free} ({} GiB) in {} extents", (free * cluster) >> 30, runs.len());
    for (label, limit) in [("largest", 1usize), ("top 10", 10), ("top 100", 100), ("top 1000", 1000)] {
        let sum: u64 = runs.iter().take(limit).sum();
        println!("  {label:<9} {:>8} MiB", (sum * cluster) >> 20);
    }
    let zone = volume.boot.mft_lcn..(volume.boot.mft_lcn + total / 8).min(total);
    let mut zone_free = 0u64;
    let mut zone_large = 0usize;
    let mut cluster_at = 0u64;
    let mut start: Option<u64> = None;
    let close = |from: u64, to: u64, zone_free: &mut u64, zone_large: &mut usize| {
        let inside = to.min(zone.end).saturating_sub(from.max(zone.start));
        *zone_free += inside;
        if inside * cluster >= 1 << 30 {
            *zone_large += 1;
        }
    };
    while cluster_at < total {
        let used = raw[(cluster_at / 8) as usize] & (1 << (cluster_at % 8)) != 0;
        match (used, start) {
            (false, None) => start = Some(cluster_at),
            (true, Some(from)) => {
                close(from, cluster_at, &mut zone_free, &mut zone_large);
                start = None;
            }
            _ => {}
        }
        cluster_at += 1;
    }
    if let Some(from) = start {
        close(from, total, &mut zone_free, &mut zone_large);
    }
    println!(
        "mft zone          clusters {}..{} ({} GiB), free inside {} GiB, extents >= 1 GiB inside {zone_large}",
        zone.start,
        zone.end,
        ((zone.end - zone.start) * cluster) >> 30,
        (zone_free * cluster) >> 30
    );
    for (label, min) in [(">= 1 GiB", 1u64 << 30), (">= 100 MiB", 100 << 20), (">= 1 MiB", 1 << 20), ("< 1 MiB", 0)] {
        let count = runs.iter().filter(|&&r| r * cluster >= min).count();
        println!("  extents {label:<10} {count}");
    }
    Ok(())
}

fn record_layout(volume: &Volume, number: u64) -> Result<()> {
    let inode = volume.inode(number)?;
    for owner in inode.records() {
        let role = if owner.number == number { "base" } else { "extension" };
        for attribute in owner.attributes().flatten() {
            let place = match attribute.is_resident() {
                true => format!("resident {} bytes", attribute.value_size()),
                false => attribute.non_resident().map_or("non-resident ?".into(), |nr| format!("non-resident vcn {}.. data {} allocated {}", nr.lowest_vcn, nr.data_size, nr.allocated_size)),
            };
            println!("layout {number} {role} {} {} named={} {place}", owner.number, attribute.kind().label(), attribute.name_length() > 0);
        }
    }
    Ok(())
}

fn split_layouts(volume: &Volume) -> Result<()> {
    let mut facts: BTreeMap<String, usize> = BTreeMap::new();
    let mut largest_list = 0;
    let mut examples = Vec::new();
    for number in 0..volume.record_count() {
        let Ok(record) = volume.record(number) else { continue };
        if !record.in_use() || record.is_extension() {
            continue;
        }
        let has_list = record.attributes().flatten().any(|a| a.kind() == AttributeType::ATTRIBUTE_LIST);
        if !has_list {
            continue;
        }
        let Ok(inode) = volume.inode(number) else { continue };
        let mut groups: BTreeMap<StreamKey, Vec<Piece>> = BTreeMap::new();
        for owner in inode.records() {
            for attribute in owner.attributes().flatten() {
                if attribute.is_resident() || attribute.kind() == AttributeType::ATTRIBUTE_LIST {
                    continue;
                }
                if let Ok(nr) = attribute.non_resident() {
                    groups.entry((attribute.kind().0, attribute.name_units())).or_default().push((owner.number, nr, owner.free_bytes()));
                }
            }
        }
        for owner in inode.records().filter(|r| r.number != number) {
            for attribute in owner.attributes().flatten().filter(|a| a.is_resident()) {
                let label = attribute.kind().label();
                *facts.entry(format!("{label} resident in an extension record, named={}", attribute.name_length() > 0)).or_default() += 1;
            }
        }
        let list_size = record.attributes().flatten().find(|a| a.kind() == AttributeType::ATTRIBUTE_LIST).map_or(0, |a| a.value_size());
        largest_list = largest_list.max(list_size);
        let list_resident = record.attributes().flatten().any(|a| a.kind() == AttributeType::ATTRIBUTE_LIST && a.is_resident());
        *facts.entry(format!("list resident={list_resident}")).or_default() += 1;
        for ((kind, _), mut pieces) in groups.into_iter().filter(|(_, p)| p.len() > 1) {
            pieces.sort_by_key(|(_, nr, _)| nr.lowest_vcn);
            let label = AttributeType(kind).label();
            let first_in_base = pieces[0].0 == number;
            *facts.entry(format!("{label} split: first piece in base={first_in_base}")).or_default() += 1;
            let later_sizes_zero = pieces[1..].iter().all(|(_, nr, _)| nr.allocated_size == 0 && nr.data_size == 0 && nr.initialized_size == 0);
            *facts.entry(format!("{label} split: later pieces have zero sizes={later_sizes_zero}")).or_default() += 1;
            let base_has_piece = pieces.iter().any(|(owner, _, _)| *owner == number);
            *facts.entry(format!("{label} split: some piece in base={base_has_piece}")).or_default() += 1;
            let per_record: Vec<usize> = pieces.iter().map(|(owner, _, _)| pieces.iter().filter(|(o, _, _)| o == owner).count()).collect();
            *facts.entry(format!("{label} split: one piece per record={}", per_record.iter().all(|&c| c == 1))).or_default() += 1;
            if examples.len() < 12 {
                let shape: Vec<String> = pieces.iter().map(|(owner, nr, free)| format!("{}{}:{}runs/free{}", if *owner == number { "B" } else { "E" }, owner, nr.runs.len(), free)).collect();
                examples.push(format!("record {number} {label} {} pieces [{}]", pieces.len(), shape.join(" ")));
            }
        }
    }
    for (fact, count) in facts {
        println!("split fact        {count:>6}  {fact}");
    }
    println!("largest list      {largest_list} bytes");
    for example in examples {
        println!("  {example}");
    }
    Ok(())
}

fn mapped_versus_allocated(volume: &Volume) -> Result<()> {
    let cluster = volume.cluster_size() as u64;
    let mut facts: BTreeMap<String, usize> = BTreeMap::new();
    for number in 0..volume.record_count() {
        let Ok(record) = volume.record(number) else { continue };
        if !record.in_use() || record.is_extension() {
            continue;
        }
        let Ok(inode) = volume.inode(number) else { continue };
        let mut streams: BTreeMap<(u32, Vec<u16>), (u64, u64, u16)> = BTreeMap::new();
        for owner in inode.records() {
            for attribute in owner.attributes().flatten() {
                if attribute.is_resident() || attribute.kind() == AttributeType::ATTRIBUTE_LIST {
                    continue;
                }
                let Ok(nr) = attribute.non_resident() else { continue };
                let entry = streams.entry((attribute.kind().0, attribute.name_units())).or_insert((0, 0, attribute.flags()));
                entry.0 = entry.0.max(nr.highest_vcn.wrapping_add(1));
                if nr.lowest_vcn == 0 {
                    entry.1 = nr.allocated_size;
                }
            }
        }
        for ((kind, _), (mapped_end, allocated, flags)) in streams {
            let label = AttributeType(kind).label();
            let shape = if flags & 0x00FF != 0 {
                "compressed"
            } else if flags & 0x8000 != 0 {
                "sparse"
            } else {
                "plain"
            };
            let verdict = match (mapped_end * cluster).cmp(&allocated) {
                std::cmp::Ordering::Equal => "mapped == allocated",
                std::cmp::Ordering::Less => "mapped < allocated",
                std::cmp::Ordering::Greater => "mapped > allocated",
            };
            *facts.entry(format!("{label} {shape}: {verdict}")).or_default() += 1;
        }
    }
    for (fact, count) in facts {
        println!("size fact         {count:>7}  {fact}");
    }
    Ok(())
}

fn index_allocation_shapes(volume: &Volume) -> Result<()> {
    let block = volume.boot.index_block_size as u64;
    let mut facts: BTreeMap<String, usize> = BTreeMap::new();
    let mut runs_hist: BTreeMap<usize, usize> = BTreeMap::new();
    let i30: Vec<u16> = "$I30".encode_utf16().collect();
    for number in 0..volume.record_count() {
        let Ok(record) = volume.record(number) else { continue };
        if !record.in_use() || record.is_extension() || !record.is_directory() {
            continue;
        }
        let Ok(inode) = volume.inode(number) else { continue };
        let Ok(Some(ntfs::data::Stream::NonResident(layout))) = inode.stream(AttributeType::INDEX_ALLOCATION, &i30) else { continue };
        let bitmap = volume.read_stream(&inode, AttributeType::BITMAP, &i30).unwrap_or_default();
        let blocks = layout.data_size / block;
        let used = (0..blocks).filter(|&i| bitmap.get((i / 8) as usize).is_some_and(|b| b & (1 << (i % 8)) != 0)).count() as u64;
        *facts
            .entry(format!(
                "allocated {} data",
                match layout.allocated_size.cmp(&layout.data_size) {
                    std::cmp::Ordering::Equal => "==",
                    std::cmp::Ordering::Greater => ">",
                    std::cmp::Ordering::Less => "<",
                }
            ))
            .or_default() += 1;
        *facts.entry(format!("free blocks below data size: {}", if used < blocks { "some" } else { "none" })).or_default() += 1;
        if layout.allocated_size > layout.data_size {
            *facts.entry(format!("spare beyond data: {} blocks", ((layout.allocated_size - layout.data_size) / block).min(8))).or_default() += 1;
        }
        *runs_hist.entry(layout.runs.len().min(20)).or_default() += 1;
        let bitmap_resident = inode.find(AttributeType::BITMAP, &i30).ok().and_then(|found| found.first().map(|a| a.is_resident()));
        *facts.entry(format!("$I30 bitmap resident: {bitmap_resident:?}")).or_default() += 1;
        *facts
            .entry(format!(
                "blocks: {}",
                match blocks {
                    0..=63 => "<64",
                    64..=511 => "64-511",
                    512..=4095 => "512-4095",
                    _ => ">=4096",
                }
            ))
            .or_default() += 1;
        if blocks >= 64 {
            *facts.entry(format!("dirs with >= 64 blocks: runs per 64 blocks <= 4: {}", layout.runs.len() as u64 * 64 / blocks <= 4)).or_default() += 1;
        }
    }
    for (fact, count) in facts {
        println!("index fact        {count:>6}  {fact}");
    }
    for (runs, count) in runs_hist {
        println!("index runs        {count:>6}  {runs}{}", if runs == 20 { "+" } else { "" });
    }
    Ok(())
}
