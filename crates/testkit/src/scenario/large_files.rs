use ntfs::Volume;
use ntfs::data::Stream;
use ntfs::files::Kind;
use ntfs::mft::{AttributeType, FileReference};

use super::workloads::{Expect, Expectation, pattern, write_model};
use super::{Harness, Outcome};

const CHUNK: usize = 64 * 1024;

pub fn run(harness: &mut Harness) -> Outcome<Expectation> {
    let root = harness.volume.inode(5)?.reference();
    let dir = harness.apply("create large directory", true, |v| v.create(root, "mntr-large", Kind::Directory))?;

    let spread = harness.apply("create spread", true, |v| v.create(dir, "spread.bin", Kind::File))?;
    let mut spread_model = Vec::new();
    let content = pattern(11, 3 * 1024 * 1024 + 333);
    for (i, chunk) in content.chunks(CHUNK).enumerate() {
        harness.apply(&format!("append spread chunk {i}"), true, |v| v.write(spread, (i * CHUNK) as u64, chunk))?;
        write_model(&mut spread_model, i * CHUNK, chunk);
    }
    report_pieces(harness, spread, "after appends")?;
    let across = pattern(12, 700_000);
    harness.apply("overwrite across pieces", true, |v| v.write(spread, 900_001, &across))?;
    write_model(&mut spread_model, 900_001, &across);
    harness.apply("shrink dropping pieces", true, |v| v.truncate(spread, 1536 * 1024))?;
    spread_model.truncate(1536 * 1024);
    harness.apply("shrink inside a piece", true, |v| v.truncate(spread, 1024 * 1024 + 5))?;
    spread_model.truncate(1024 * 1024 + 5);
    harness.apply("extend spread by truncate", true, |v| v.truncate(spread, 2 * 1024 * 1024))?;
    spread_model.resize(2 * 1024 * 1024, 0);
    let late = pattern(13, 5000);
    harness.apply("write beyond valid data", true, |v| v.write(spread, 2 * 1024 * 1024 - 100, &late))?;
    write_model(&mut spread_model, 2 * 1024 * 1024 - 100, &late);
    report_pieces(harness, spread, "after reshaping")?;

    let meta: Vec<u16> = "meta".encode_utf16().collect();
    harness.apply("named stream on listed file", true, |v| v.write_stream(spread, &meta, 0, &pattern(14, 300)))?;
    let named = pattern(15, 600 * 1024);
    for (i, chunk) in named.chunks(CHUNK).enumerate() {
        harness.apply(&format!("grow named stream {i}"), true, |v| v.write_stream(spread, &meta, (i * CHUNK) as u64, chunk))?;
    }
    expect_stream(harness, spread, &meta, Some(&named))?;
    harness.apply("remove spread named stream", true, |v| v.remove_stream(spread, &meta))?;
    expect_stream(harness, spread, &meta, None)?;

    tag_streams(harness, spread, &mut spread_model)?;

    let burst = harness.apply("create burst", true, |v| v.create(dir, "burst.bin", Kind::File))?;
    let burst_content = pattern(16, 1024 * 1024 - 7);
    harness.apply("spill in one write", true, |v| v.write(burst, 0, &burst_content))?;
    report_pieces(harness, burst, "after one write")?;
    harness.apply("truncate spread file to zero", true, |v| v.truncate(burst, 0))?;
    let regrown = pattern(17, 300 * 1024);
    harness.apply("regrow emptied file", true, |v| v.write(burst, 0, &regrown))?;

    let doomed = harness.apply("create doomed", true, |v| v.create(dir, "doomed.bin", Kind::File))?;
    harness.apply("spill doomed", true, |v| v.write(doomed, 0, &pattern(18, 1536 * 1024)))?;
    harness.apply("remove spread file", true, |v| v.remove(dir, "doomed.bin"))?;

    let plain = harness.apply("create plain", true, |v| v.create(dir, "plain.bin", Kind::File))?;
    let mut plain_model = pattern(19, 700);
    harness.apply("write plain", true, |v| v.write(plain, 0, &plain_model))?;
    let grown = pattern(20, 90_000);
    harness.apply("grow unnamed stream through write_stream", true, |v| v.write_stream(plain, &[], 700, &grown))?;
    write_model(&mut plain_model, 700, &grown);
    harness.apply("shrink unnamed stream through truncate_stream", true, |v| v.truncate_stream(plain, &[], 50_000))?;
    plain_model.truncate(50_000);

    Ok(vec![
        ("mntr-large".into(), Expect::Directory),
        ("mntr-large/spread.bin".into(), Expect::File(spread_model)),
        ("mntr-large/burst.bin".into(), Expect::File(regrown)),
        ("mntr-large/plain.bin".into(), Expect::File(plain_model)),
    ])
}

fn tag_streams(harness: &mut Harness, spread: FileReference, model: &mut Vec<u8>) -> Outcome<()> {
    let mut tags = Vec::new();
    for i in 0..40 {
        let tag = format!("tag{i:02}");
        let name: Vec<u16> = tag.encode_utf16().collect();
        match harness.try_apply(&format!("add tag stream {i}"), true, |v| v.write_stream(spread, &name, 0, tag.as_bytes()))? {
            Ok(()) => tags.push((name, tag)),
            Err(ntfs::Error::NoSpace(_)) => break,
            Err(e) => harness.fail(format!("add tag stream {i}: {e}")),
        }
    }
    let resident = list_is_resident(&harness.volume, spread)?;
    println!("record {} holds {} tag streams, attribute list resident: {resident:?}", spread.record(), tags.len());
    if resident != Some(false) {
        harness.fail(format!("record {}: expected the attribute list to move out of the base record", spread.record()));
    }
    let tail = pattern(19, 3 * CHUNK + 17);
    let at = model.len();
    harness.apply("grow spread with list outside", true, |v| v.write(spread, at as u64, &tail))?;
    write_model(model, at, &tail);
    for (i, (name, _)) in tags.iter().enumerate().filter(|(i, _)| i % 2 == 0) {
        harness.apply(&format!("remove tag stream {i}"), true, |v| v.remove_stream(spread, name))?;
    }
    for (i, (name, tag)) in tags.iter().enumerate() {
        expect_stream(harness, spread, name, (i % 2 == 1).then_some(tag.as_bytes()))?;
    }
    Ok(())
}

fn list_is_resident(volume: &Volume, file: FileReference) -> Outcome<Option<bool>> {
    let base = volume.record(file.record())?;
    let Some(slot) = base.slot(AttributeType::ATTRIBUTE_LIST, &[])? else { return Ok(None) };
    Ok(Some(base.bytes()[slot.offset + 8] == 0))
}

fn report_pieces(harness: &mut Harness, file: FileReference, when: &str) -> Outcome<()> {
    let inode = harness.volume.inode(file.record())?;
    let runs = match inode.stream(AttributeType::DATA, &[])? {
        Some(Stream::NonResident(layout)) => layout.runs.len(),
        _ => 0,
    };
    println!("record {} {when}: {runs} runs across {} extension records", file.record(), inode.extensions.len());
    if inode.extensions.is_empty() {
        harness.fail(format!("record {} {when}: expected the run list to spill into extension records", file.record()));
    }
    Ok(())
}

fn expect_stream(harness: &mut Harness, file: FileReference, name: &[u16], wanted: Option<&[u8]>) -> Outcome<()> {
    let found = read_stream(&harness.volume, file, name)?;
    if found.as_deref() != wanted {
        harness.fail(format!("record {} named stream: expected {:?} bytes, found {:?}", file.record(), wanted.map(|w| w.len()), found.map(|f| f.len())));
    }
    Ok(())
}

fn read_stream(volume: &Volume, file: FileReference, name: &[u16]) -> ntfs::Result<Option<Vec<u8>>> {
    let inode = volume.inode(file.record())?;
    let Some(stream) = inode.stream(AttributeType::DATA, name)? else { return Ok(None) };
    let mut bytes = vec![0u8; stream.size() as usize];
    stream.read(&volume.disk, volume.cluster_size(), 0, &mut bytes)?;
    Ok(Some(bytes))
}
