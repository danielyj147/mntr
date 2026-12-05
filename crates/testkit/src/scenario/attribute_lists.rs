use std::collections::BTreeMap;

use ntfs::Volume;
use ntfs::directory::FileName;
use ntfs::files::Kind;
use ntfs::mft::{AttributeType, FileReference};

use super::workloads::{Expect, Expectation, crash_worthy, pattern, write_model};
use super::{Harness, Outcome};

const ROOT: u64 = 5;
const FIRST_USER: u64 = 16;
const PROMOTION_WINDOW: usize = 4;
const KEPT_PREFIX: u64 = 3 * 1024 * 1024;

struct Directory {
    record: u64,
    reference: FileReference,
    path: String,
}

struct ListFile {
    record: u64,
    parent: FileReference,
    leaf: String,
    path: String,
    parent_path: String,
    size: u64,
    extensions: usize,
}

#[derive(Default)]
struct Tally(BTreeMap<String, usize>);

impl Tally {
    fn add(&mut self, outcome: impl Into<String>) {
        *self.0.entry(outcome.into()).or_default() += 1;
    }

    fn refusal(&mut self, path: &str, error: &ntfs::Error) -> bool {
        match error {
            ntfs::Error::NoSpace(_) => self.add(format!("{path}: refused, no space in record")),
            ntfs::Error::Unsupported(reason) => self.add(format!("{path}: refused, unsupported ({reason})")),
            ntfs::Error::TooLarge(reason) => self.add(format!("{path}: refused, too large ({reason})")),
            _ => return false,
        }
        true
    }
}

pub fn run(harness: &mut Harness, per_directory: usize) -> Outcome<Expectation> {
    let directories = directories_with_attribute_lists(&harness.volume)?;
    if directories.is_empty() {
        return Err("fixture has no directory with an attribute list".into());
    }
    for directory in &directories {
        harness.redact(&directory.path, format!("<record {}>", directory.record));
    }
    println!("directories with lists  {}", directories.len());
    let mut tally = Tally::default();
    let mut expect = Vec::new();
    let mut step = 0;
    for directory in &directories {
        let mut created = Vec::new();
        for i in 0..per_directory {
            let name = format!("mntr-al-{i:04}");
            let before = layout(&harness.volume, directory.record)?;
            let label = format!("create {i} in record {}", directory.record);
            let outcome = harness.volume.transaction(|v| v.create(directory.reference, &name, Kind::File));
            step += 1;
            match outcome {
                Ok(_) => {
                    created.push(i);
                    expect.push((format!("{}/{name}", directory.path), Expect::File(Vec::new())));
                    let after = layout(&harness.volume, directory.record)?;
                    let structural = if !before.has_allocation && after.has_allocation {
                        tally.add(format!("promotion: root in {}, allocation placed in {}", before.root_home, after.allocation_home));
                        true
                    } else if after.blocks > before.blocks {
                        tally.add(format!("block split in list directory (allocation in {})", after.allocation_home));
                        true
                    } else {
                        tally.add("create in list directory");
                        false
                    };
                    harness.admit(&label, structural || i < PROMOTION_WINDOW || crash_worthy(step), None)?;
                }
                Err(e) if tally.refusal("create in list directory", &e) => break,
                Err(e) => {
                    harness.fail(format!("{label}: {e}"));
                    break;
                }
            }
        }
        for &i in created.iter().step_by(3) {
            let name = format!("mntr-al-{i:04}");
            harness.apply(&format!("remove {i} in record {}", directory.record), crash_worthy(step), |v| v.remove(directory.reference, &name))?;
            step += 1;
            tally.add("remove from list directory");
            let at = expect.iter().position(|(p, _)| *p == format!("{}/{name}", directory.path)).unwrap();
            expect[at].1 = Expect::Absent;
        }
    }
    list_files(harness, &mut expect, &mut tally, per_directory)?;
    streams_held_in_extensions(harness, &mut expect, &mut tally)?;
    for pair in directories.windows(2) {
        let (from, to) = (&pair[0], &pair[1]);
        let name = "mntr-al-0001";
        let moved = format!("mntr-al-moved-{}", from.record);
        let from_path = format!("{}/{name}", from.path);
        let Some(at) = expect.iter().position(|(p, e)| *p == from_path && *e != Expect::Absent) else { continue };
        let label = format!("rename record {} -> record {}", from.record, to.record);
        match harness.try_apply(&label, true, |v| v.rename(from.reference, name, to.reference, &moved, false))? {
            Ok(()) => {
                tally.add("rename between list directories");
                expect[at].1 = Expect::Absent;
                expect.push((format!("{}/{moved}", to.path), Expect::File(Vec::new())));
            }
            Err(e) if tally.refusal("rename between list directories", &e) => {}
            Err(e) => harness.fail(format!("{label}: {e}")),
        }
    }
    for (outcome, count) in &tally.0 {
        println!("  {count:>5}  {outcome}");
    }
    Ok(expect)
}

fn list_files(harness: &mut Harness, expect: &mut Expectation, tally: &mut Tally, count: usize) -> Outcome<()> {
    let files = files_with_attribute_lists(&harness.volume)?;
    println!("files with lists        {}", files.len());
    for file in &files {
        harness.redact(&file.path, format!("<record {}>", file.record));
        harness.redact(&file.parent_path, format!("<record {}>", file.parent.record()));
    }
    let take = count.min(files.len() / 2);
    for file in files.iter().take(take) {
        let renamed = format!("mntr-al-renamed-{}", file.record);
        let label = format!("rename list file record {}", file.record);
        match harness.try_apply(&label, true, |v| v.rename(file.parent, &file.leaf, file.parent, &renamed, false))? {
            Ok(()) => {
                tally.add("rename of list file");
                expect.push((file.path.clone(), Expect::Absent));
                expect.push((format!("{}/{renamed}", file.parent_path), Expect::Sized(file.size)));
            }
            Err(e) if tally.refusal("rename of list file", &e) => expect.push((file.path.clone(), Expect::Sized(file.size))),
            Err(e) => harness.fail(format!("{label}: {e}")),
        }
    }
    for file in files.iter().skip(take).take(take) {
        let label = format!("remove list file record {}", file.record);
        match harness.try_apply(&label, true, |v| v.remove(file.parent, &file.leaf))? {
            Ok(()) => {
                tally.add(format!("remove of list file with {} extension records", if file.extensions > 1 { "several" } else { "one" }));
                expect.push((file.path.clone(), Expect::Absent));
            }
            Err(e) if tally.refusal("remove of list file", &e) => expect.push((file.path.clone(), Expect::Sized(file.size))),
            Err(e) => harness.fail(format!("{label}: {e}")),
        }
    }
    for file in files.iter().skip(2 * take).take(take) {
        let outcome = rewrite_list_file(harness, tally, file)?;
        expect.push((file.path.clone(), outcome));
    }
    Ok(())
}

fn streams_held_in_extensions(harness: &mut Harness, expect: &mut Expectation, tally: &mut Tally) -> Outcome<()> {
    let mut held = Vec::new();
    for number in FIRST_USER..harness.volume.record_count() {
        let Ok(record) = harness.volume.record(number) else { continue };
        if !record.in_use() || !record.is_extension() {
            continue;
        }
        for attribute in record.attributes().flatten() {
            if attribute.kind() == AttributeType::DATA && attribute.is_resident() {
                held.push((record.base().record(), attribute.name_units(), attribute.resident_value()?.to_vec()));
            }
        }
    }
    println!("resident streams held in extension records {}", held.len());
    for (owner, name, value) in held {
        let Some(path) = path_of(&harness.volume, owner)? else { continue };
        harness.redact(&path, format!("<record {owner}>"));
        let reference = harness.volume.inode(owner)?.reference();
        let grown = pattern(owner + 7, 200 * 1024);
        let kind = if name.is_empty() { "unnamed" } else { "named" };
        let label = format!("grow {kind} resident stream held in an extension of record {owner}");
        let mut model = value.clone();
        match harness.try_apply(&label, true, |v| v.write_stream(reference, &name, value.len() as u64, &grown))? {
            Ok(()) => {
                tally.add(format!("grow {kind} resident stream held in an extension record"));
                write_model(&mut model, value.len(), &grown);
            }
            Err(e) if tally.refusal(&format!("grow {kind} resident stream held in an extension record"), &e) => {}
            Err(e) => harness.fail(format!("{label}: {e}")),
        }
        let stored = match harness.volume.inode(owner)?.stream(AttributeType::DATA, &name)? {
            Some(stream) => {
                let mut bytes = vec![0u8; stream.size() as usize];
                stream.read(&harness.volume.disk, harness.volume.cluster_size(), 0, &mut bytes)?;
                bytes
            }
            None => Vec::new(),
        };
        if stored != model {
            harness.fail(format!("{label}: stream holds {} bytes that differ from the {} expected", stored.len(), model.len()));
        }
        if name.is_empty() {
            expect.push((path, Expect::File(model)));
        }
    }
    Ok(())
}

fn rewrite_list_file(harness: &mut Harness, tally: &mut Tally, file: &ListFile) -> Outcome<Expect> {
    let reference = harness.volume.inode(file.record)?.reference();
    let kept = file.size.min(KEPT_PREFIX);
    let mut model = vec![0u8; kept as usize];
    match harness.volume.inode(file.record)?.stream(AttributeType::DATA, &[])? {
        Some(stream) => stream.read(&harness.volume.disk, harness.volume.cluster_size(), 0, &mut model)?,
        None => return Ok(Expect::Sized(file.size)),
    };
    let shrink = format!("shrink list file record {}", file.record);
    match harness.try_apply(&shrink, true, |v| v.truncate(reference, kept))? {
        Ok(()) => tally.add(format!("shrink of list file with {} extension records", file.extensions)),
        Err(e) if tally.refusal("shrink of list file", &e) => return Ok(Expect::Sized(file.size)),
        Err(e) => {
            harness.fail(format!("{shrink}: {e}"));
            return Ok(Expect::Sized(file.size));
        }
    }
    let steps: [(String, u64, Vec<u8>); 2] = [
        (format!("append to list file record {}", file.record), kept, pattern(file.record, 256 * 1024 + 11)),
        (format!("overwrite list file record {}", file.record), kept / 3, pattern(file.record + 1, 10_000)),
    ];
    for (label, offset, bytes) in steps {
        let kind = label.split(" record").next().unwrap_or("write").to_string();
        match harness.try_apply(&label, true, |v| v.write(reference, offset, &bytes))? {
            Ok(()) => {
                tally.add(kind);
                write_model(&mut model, offset as usize, &bytes);
            }
            Err(e) if tally.refusal(&kind, &e) => {}
            Err(e) => harness.fail(format!("{label}: {e}")),
        }
    }
    Ok(Expect::File(model))
}

struct Layout {
    has_allocation: bool,
    blocks: u64,
    root_home: &'static str,
    allocation_home: &'static str,
}

fn layout(volume: &Volume, directory: u64) -> Outcome<Layout> {
    let inode = volume.inode(directory)?;
    let i30: Vec<u16> = "$I30".encode_utf16().collect();
    let home = |kind: AttributeType| -> &'static str {
        match inode.records().find(|r| r.slot(kind, &i30).ok().flatten().is_some()) {
            Some(r) if r.number == directory => "base",
            Some(_) => "extension",
            None => "nowhere",
        }
    };
    let allocation = inode.stream(AttributeType::INDEX_ALLOCATION, &i30)?;
    Ok(Layout {
        has_allocation: allocation.is_some(),
        blocks: allocation.map_or(0, |s| s.size() / volume.boot.index_block_size as u64),
        root_home: home(AttributeType::INDEX_ROOT),
        allocation_home: home(AttributeType::INDEX_ALLOCATION),
    })
}

fn files_with_attribute_lists(volume: &Volume) -> Outcome<Vec<ListFile>> {
    let mut files = Vec::new();
    for number in FIRST_USER..volume.record_count() {
        let Ok(base) = volume.record(number) else { continue };
        if !base.in_use() || base.is_extension() || base.is_directory() {
            continue;
        }
        let inode = volume.inode(number)?;
        if inode.extensions.is_empty() {
            continue;
        }
        let names = file_names(&inode)?;
        let [name] = names.iter().filter(|n| !n.namespace.is_dos_only()).collect::<Vec<_>>()[..] else { continue };
        if name.parent.record() == ROOT {
            continue;
        }
        let Some(path) = path_of(volume, number)? else { continue };
        let Some(parent_path) = path_of(volume, name.parent.record())? else { continue };
        files.push(ListFile {
            record: number,
            parent: name.parent,
            leaf: String::from_utf16(&name.name)?,
            path,
            parent_path,
            size: inode.stream(AttributeType::DATA, &[])?.map_or(0, |s| s.size()),
            extensions: inode.extensions.len(),
        });
    }
    Ok(files)
}

fn directories_with_attribute_lists(volume: &Volume) -> Outcome<Vec<Directory>> {
    let mut found = Vec::new();
    for number in FIRST_USER..volume.record_count() {
        let Ok(base) = volume.record(number) else { continue };
        if !base.in_use() || base.is_extension() || !base.is_directory() {
            continue;
        }
        let inode = volume.inode(number)?;
        if inode.extensions.is_empty() {
            continue;
        }
        if let Some(path) = path_of(volume, number)? {
            found.push(Directory { record: number, reference: inode.reference(), path });
        }
    }
    Ok(found)
}

fn file_names(inode: &ntfs::volume::Inode) -> Outcome<Vec<FileName>> {
    Ok(inode.find(AttributeType::FILE_NAME, &[])?.iter().filter_map(|a| a.resident_value().ok()).filter_map(|v| FileName::parse(v).ok()).collect())
}

fn path_of(volume: &Volume, mut number: u64) -> Outcome<Option<String>> {
    let mut components = Vec::new();
    while number != ROOT {
        let inode = volume.inode(number)?;
        let names = file_names(&inode)?;
        let Some(name) = names.iter().find(|n| !n.namespace.is_dos_only()) else { return Ok(None) };
        let Ok(text) = String::from_utf16(&name.name) else { return Ok(None) };
        if number < FIRST_USER || text.starts_with('$') || components.len() > 64 {
            return Ok(None);
        }
        components.push(text);
        number = name.parent.record();
    }
    components.reverse();
    Ok(Some(components.join("/")).filter(|p| !p.is_empty()))
}
