use ntfs::files::Kind;
use ntfs::mft::FileReference;

use super::{Harness, Outcome};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    File(Vec<u8>),
    Sized(u64),
    Directory,
    Absent,
}

pub type Expectation = Vec<(String, Expect)>;

pub fn run(harness: &mut Harness, workload: &str, argument: Option<&str>) -> Outcome<Expectation> {
    let count: usize = argument.map(str::parse).transpose()?.unwrap_or(40);
    match workload {
        "create-basic" => create_basic(harness),
        "create-many" => create_many(harness, count),
        "remove-many" => remove_many(harness, count),
        "churn" => churn(harness, count),
        "name-probe" => name_probe(harness),
        "data" => data(harness),
        "rename" => rename(harness),
        "session" => session(harness, true),
        "session-left-dirty" => session(harness, false),
        "recover" => recover(harness, false),
        "recover-foreign" => recover(harness, true),
        "health-gates" => health_gates(harness),
        "attribute-lists" => super::attribute_lists::run(harness, count),
        "large-files" => super::large_files::run(harness),
        other => Err(format!("unknown workload {other}").into()),
    }
}

fn root(harness: &Harness) -> Outcome<FileReference> {
    Ok(harness.volume.root()?.reference())
}

fn create_basic(harness: &mut Harness) -> Outcome<Expectation> {
    let root = root(harness)?;
    harness.apply("create file", true, |v| v.create(root, "mntr-alpha.txt", Kind::File))?;
    let dir = harness.apply("create directory", true, |v| v.create(root, "mntr-dir", Kind::Directory))?;
    harness.apply("create nested file", true, |v| v.create(dir, "inner file.txt", Kind::File))?;
    harness.apply("create posix-only name", true, |v| v.create(dir, "what?.txt", Kind::File))?;
    match harness.volume.transaction(|v| v.create(root, "MNTR-ALPHA.TXT", Kind::File)) {
        Err(ntfs::Error::Exists) => {}
        other => harness.fail(format!("case-insensitive duplicate create returned {other:?}")),
    }
    Ok(vec![
        ("mntr-alpha.txt".into(), Expect::File(Vec::new())),
        ("mntr-dir".into(), Expect::Directory),
        ("mntr-dir/inner file.txt".into(), Expect::File(Vec::new())),
        ("mntr-dir/what?.txt".into(), Expect::File(Vec::new())),
    ])
}

fn name(i: usize) -> String {
    format!("file-{i:05}-{}.dat", "x".repeat(i % 37))
}

pub fn crash_worthy(i: usize) -> bool {
    i < 6 || i.is_power_of_two() || i.is_multiple_of(997)
}

fn create_many(harness: &mut Harness, count: usize) -> Outcome<Expectation> {
    let root = root(harness)?;
    let dir = harness.apply("create directory", true, |v| v.create(root, "mntr-many", Kind::Directory))?;
    let mut expect = vec![("mntr-many".to_string(), Expect::Directory)];
    for i in 0..count {
        let label = format!("create {i}");
        let n = name(i);
        harness.apply(&label, crash_worthy(i), |v| v.create(dir, &n, Kind::File))?;
        expect.push((format!("mntr-many/{n}"), Expect::File(Vec::new())));
    }
    Ok(expect)
}

fn remove_many(harness: &mut Harness, count: usize) -> Outcome<Expectation> {
    let mut expect = create_many(harness, count)?;
    let dir = harness.volume.resolve("mntr-many")?.reference();
    let mut order: Vec<usize> = (0..count).collect();
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    for i in (1..order.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        order.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    for (step, &i) in order.iter().take(count * 3 / 4).enumerate() {
        let n = name(i);
        harness.apply(&format!("remove {i}"), crash_worthy(step), |v| v.remove(dir, &n))?;
        expect[i + 1].1 = Expect::Absent;
    }
    empty_and_remove_directory(harness)?;
    expect.push(("mntr-emptied".into(), Expect::Absent));
    Ok(expect)
}

fn empty_and_remove_directory(harness: &mut Harness) -> Outcome<()> {
    const FILES: usize = 160;
    let root = root(harness)?;
    let emptied = harness.apply("create emptied directory", true, |v| v.create(root, "mntr-emptied", Kind::Directory))?;
    for i in 0..FILES {
        let n = format!("gone-{i:04}");
        harness.apply(&format!("create gone {i}"), false, |v| v.create(emptied, &n, Kind::File))?;
    }
    for i in 0..FILES {
        let n = format!("gone-{i:04}");
        harness.apply(&format!("remove gone {i}"), crash_worthy(i), |v| v.remove(emptied, &n))?;
    }
    harness.apply("remove emptied directory", true, |v| v.remove(root, "mntr-emptied"))?;
    Ok(())
}

fn churn(harness: &mut Harness, count: usize) -> Outcome<Expectation> {
    let root = root(harness)?;
    let dir = harness.apply("create directory", true, |v| v.create(root, "mntr-churn", Kind::Directory))?;
    let mut present = std::collections::BTreeSet::new();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    for step in 0..count {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let i = (seed % (count as u64 / 2 + 8)) as usize;
        let n = name(i);
        if present.contains(&i) {
            harness.apply(&format!("churn remove {i}"), crash_worthy(step), |v| v.remove(dir, &n))?;
            present.remove(&i);
        } else {
            harness.apply(&format!("churn create {i}"), crash_worthy(step), |v| v.create(dir, &n, Kind::File))?;
            present.insert(i);
        }
    }
    let mut expect = vec![("mntr-churn".to_string(), Expect::Directory)];
    for i in 0..count / 2 + 8 {
        let state = if present.contains(&i) { Expect::File(Vec::new()) } else { Expect::Absent };
        expect.push((format!("mntr-churn/{}", name(i)), state));
    }
    Ok(expect)
}

pub const PROBE_NAMES: &[&str] = &[
    "q?.txt",
    "s*.txt",
    "c:.txt",
    "lt<.txt",
    "gt>.txt",
    "bs\\.txt",
    "p|.txt",
    "dq\".txt",
    "tab\t.txt",
    "trail ",
    "trail.",
    "pua\u{F025}.txt",
    "pua\u{F029}",
    "pua\u{F022}.txt",
    "nfd-e\u{301}.txt",
    "nfc-\u{e9}.txt",
];

fn name_probe(harness: &mut Harness) -> Outcome<Expectation> {
    let root = root(harness)?;
    let dir = harness.apply("create probe directory", false, |v| v.create(root, "mntr-names", Kind::Directory))?;
    for name in PROBE_NAMES {
        harness.apply(name, false, |v| v.create(dir, name, Kind::File))?;
    }
    Ok(vec![("mntr-names".into(), Expect::Directory)])
}

pub fn pattern(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

pub fn write_model(model: &mut Vec<u8>, offset: usize, data: &[u8]) {
    if model.len() < offset + data.len() {
        model.resize(offset + data.len(), 0);
    }
    model[offset..offset + data.len()].copy_from_slice(data);
}

fn data(harness: &mut Harness) -> Outcome<Expectation> {
    let root = root(harness)?;
    let dir = harness.apply("create data directory", true, |v| v.create(root, "mntr-data", Kind::Directory))?;

    let small = harness.apply("create small", true, |v| v.create(dir, "small.txt", Kind::File))?;
    let mut small_model = Vec::new();
    harness.apply("resident write", true, |v| v.write(small, 0, b"hello"))?;
    write_model(&mut small_model, 0, b"hello");
    let grow = pattern(1, 2000);
    harness.apply("resident to non-resident", true, |v| v.write(small, 5, &grow))?;
    write_model(&mut small_model, 5, &grow);

    let big = harness.apply("create big", true, |v| v.create(dir, "big.bin", Kind::File))?;
    let mut big_model = Vec::new();
    let content = pattern(2, 3 * 1024 * 1024 + 777);
    for (i, chunk) in content.chunks(64 * 1024).enumerate() {
        let offset = i * 64 * 1024;
        harness.apply(&format!("append chunk {i}"), i < 3 || i == 48, |v| v.write(big, offset as u64, chunk))?;
        write_model(&mut big_model, offset, chunk);
    }
    let middle = pattern(3, 100_000);
    harness.apply("overwrite middle", true, |v| v.write(big, 1_000_003, &middle))?;
    write_model(&mut big_model, 1_000_003, &middle);
    harness.apply("shrink big", true, |v| v.truncate(big, 1_048_699))?;
    big_model.truncate(1_048_699);

    let gap = harness.apply("create gap", true, |v| v.create(dir, "gap.bin", Kind::File))?;
    let mut gap_model = Vec::new();
    harness.apply("write past end", true, |v| v.write(gap, 0, &pattern(4, 5000)))?;
    write_model(&mut gap_model, 0, &pattern(4, 5000));
    harness.apply("write after gap", true, |v| v.write(gap, 1_048_576, b"after the gap"))?;
    write_model(&mut gap_model, 1_048_576, b"after the gap");

    let grown = harness.apply("create grown", true, |v| v.create(dir, "grown.bin", Kind::File))?;
    harness.apply("write grown", true, |v| v.write(grown, 0, &pattern(5, 9000)))?;
    harness.apply("extend by truncate", true, |v| v.truncate(grown, 512 * 1024))?;
    let mut grown_model = pattern(5, 9000);
    grown_model.resize(512 * 1024, 0);

    let emptied = harness.apply("create emptied", true, |v| v.create(dir, "emptied.bin", Kind::File))?;
    harness.apply("write emptied", true, |v| v.write(emptied, 0, &pattern(6, 70_000)))?;
    harness.apply("truncate to zero", true, |v| v.truncate(emptied, 0))?;

    let tiny = harness.apply("create tiny", true, |v| v.create(dir, "tiny.txt", Kind::File))?;
    harness.apply("tiny write", true, |v| v.write(tiny, 0, b"0123456789"))?;
    harness.apply("tiny shrink", true, |v| v.truncate(tiny, 4))?;

    let far = harness.apply("create far", true, |v| v.create(dir, "far.bin", Kind::File))?;
    let mut far_model = Vec::new();
    harness.apply("far write into empty file", true, |v| v.write(far, 3 * 1024 * 1024 + 5, b"far away"))?;
    write_model(&mut far_model, 3 * 1024 * 1024 + 5, b"far away");

    let stretched = harness.apply("create stretched", true, |v| v.create(dir, "stretched.bin", Kind::File))?;
    harness.apply("stretched resident write", true, |v| v.write(stretched, 0, b"abc"))?;
    harness.apply("truncate resident to 2 MiB", true, |v| v.truncate(stretched, 2 * 1024 * 1024))?;
    let scribbled = harness.scribble_beyond_valid_data(stretched)?;
    if scribbled < 1024 * 1024 {
        harness.fail(format!("expected to scribble past valid data, scribbled {scribbled} bytes"));
    }
    let mut stretched_model = b"abc".to_vec();
    stretched_model.resize(2 * 1024 * 1024, 0);
    let late = pattern(7, 4096);
    harness.apply("write beyond valid data", true, |v| v.write(stretched, 1024 * 1024 + 1, &late))?;
    write_model(&mut stretched_model, 1024 * 1024 + 1, &late);

    let room = harness.volume.free_clusters_now()? * harness.volume.cluster_size() as u64 / 2;
    let target = 2 * 1024 * 1024 + room.min(6 * 1024 * 1024);
    let aborted = harness.try_apply("allocate then abort", true, |v| {
        v.truncate(stretched, target)?;
        Err::<(), _>(ntfs::Error::Unsupported("deliberate abort after allocating".into()))
    })?;
    if !matches!(aborted, Err(ntfs::Error::Unsupported(_))) {
        harness.fail(format!("deliberate abort returned {aborted:?}"));
    }

    Ok(vec![
        ("mntr-data/far.bin".into(), Expect::File(far_model)),
        ("mntr-data/stretched.bin".into(), Expect::File(stretched_model)),
        ("mntr-data".into(), Expect::Directory),
        ("mntr-data/small.txt".into(), Expect::File(small_model)),
        ("mntr-data/big.bin".into(), Expect::File(big_model)),
        ("mntr-data/gap.bin".into(), Expect::File(gap_model)),
        ("mntr-data/grown.bin".into(), Expect::File(grown_model)),
        ("mntr-data/emptied.bin".into(), Expect::File(Vec::new())),
        ("mntr-data/tiny.txt".into(), Expect::File(b"0123".to_vec())),
    ])
}

fn expect_error<T: std::fmt::Debug>(harness: &mut Harness, what: &str, outcome: ntfs::Result<T>, wanted: fn(&ntfs::Error) -> bool) {
    match outcome {
        Err(e) if wanted(&e) => {}
        other => harness.fail(format!("{what}: expected a refusal, got {other:?}")),
    }
}

fn rename(harness: &mut Harness) -> Outcome<Expectation> {
    let root = root(harness)?;
    let top = harness.apply("create top", true, |v| v.create(root, "mntr-rename", Kind::Directory))?;
    let a = harness.apply("create a", true, |v| v.create(top, "a.txt", Kind::File))?;
    harness.apply("write a", true, |v| v.write(a, 0, b"alpha"))?;
    harness.apply_with_invariant(
        "rename a to b",
        true,
        |v| v.rename(top, "a.txt", top, "b.txt", false),
        |v| Ok(read_path(v, "mntr-rename/a.txt")?.or(read_path(v, "mntr-rename/b.txt")?).as_deref() == Some(b"alpha")),
    )?;
    harness.apply("case-only rename", true, |v| v.rename(top, "b.txt", top, "B.txt", false))?;
    let sub = harness.apply("create sub", true, |v| v.create(top, "sub", Kind::Directory))?;
    harness.apply("move into sub", true, |v| v.rename(top, "B.txt", sub, "moved.txt", false))?;

    let doc = harness.apply("create doc", true, |v| v.create(top, "doc.txt", Kind::File))?;
    harness.apply("write doc v1", true, |v| v.write(doc, 0, &pattern(7, 30_000)))?;
    let tmp = harness.apply("create temp", true, |v| v.create(top, "doc.txt.sb-1234", Kind::File))?;
    harness.apply("write temp v2", true, |v| v.write(tmp, 0, &pattern(8, 12_345)))?;
    let (v1, v2) = (pattern(7, 30_000), pattern(8, 12_345));
    harness.apply_with_invariant(
        "safe-save replace",
        true,
        |v| v.rename(top, "doc.txt.sb-1234", top, "doc.txt", true),
        move |v| Ok(matches!(read_path(v, "mntr-rename/doc.txt")?, Some(c) if c == v1 || c == v2)),
    )?;

    let outer = harness.apply("create outer", true, |v| v.create(top, "outer", Kind::Directory))?;
    let inner = harness.apply("create inner", true, |v| v.create(outer, "inner", Kind::Directory))?;
    harness.apply("file in inner", true, |v| v.create(inner, "deep.txt", Kind::File))?;
    let cycle = harness.volume.transaction(|v| v.rename(top, "outer", inner, "loop", false));
    expect_error(harness, "move into own descendant", cycle, |e| matches!(e, ntfs::Error::InvalidName(_)));
    harness.apply("rename directory", true, |v| v.rename(top, "outer", top, "outer-renamed", false))?;
    harness.apply("move directory into sub", true, |v| v.rename(top, "outer-renamed", sub, "outer-moved", false))?;

    let c = harness.apply("create c", true, |v| v.create(top, "c.txt", Kind::File))?;
    harness.apply("write c", true, |v| v.write(c, 0, b"charlie"))?;
    let clash = harness.volume.transaction(|v| v.rename(top, "c.txt", top, "doc.txt", false));
    expect_error(harness, "rename onto existing without replace", clash, |e| matches!(e, ntfs::Error::Exists));
    let full = harness.apply("create full dir", true, |v| v.create(top, "full", Kind::Directory))?;
    harness.apply("file in full", true, |v| v.create(full, "x", Kind::File))?;
    let empty = harness.apply("create empty dir", true, |v| v.create(top, "empty", Kind::Directory))?;
    let _ = empty;
    let over_full = harness.volume.transaction(|v| v.rename(top, "empty", top, "full", true));
    expect_error(harness, "replace non-empty directory", over_full, |e| matches!(e, ntfs::Error::NotEmpty));
    let file_over_dir = harness.volume.transaction(|v| v.rename(top, "c.txt", top, "full", true));
    expect_error(harness, "replace directory with file", file_over_dir, |e| matches!(e, ntfs::Error::IsADirectory));
    harness.apply("replace empty directory", true, |v| v.rename(top, "full", top, "empty", true))?;

    let long_name = format!("{}.txt", "long-name-".repeat(11));
    let tight = harness.apply("create tight", true, |v| v.create(top, "tight.txt", Kind::File))?;
    harness.apply("fill tight record", true, |v| v.write(tight, 0, &pattern(9, 700)))?;
    let (to, check_path) = (long_name.clone(), format!("mntr-rename/{long_name}"));
    harness.apply_with_invariant(
        "rename full record to a long name",
        true,
        move |v| v.rename(top, "tight.txt", top, &to, false),
        move |v| Ok(read_path(v, "mntr-rename/tight.txt")?.or(read_path(v, &check_path)?) == Some(pattern(9, 700))),
    )?;
    let crowded = harness.apply("create crowded", true, |v| v.create(top, "crowded.txt", Kind::File))?;
    harness.apply("fill crowded record", true, |v| v.write(crowded, 0, &pattern(10, 700)))?;
    let tag: Vec<u16> = "tag".encode_utf16().collect();
    harness.apply_with_invariant(
        "named stream on a full record",
        true,
        move |v| v.write_stream(crowded, &tag, 0, &pattern(11, 40)),
        |v| Ok(read_path(v, "mntr-rename/crowded.txt")? == Some(pattern(10, 700))),
    )?;

    Ok(vec![
        ("mntr-rename/tight.txt".into(), Expect::Absent),
        (format!("mntr-rename/{long_name}"), Expect::File(pattern(9, 700))),
        ("mntr-rename/crowded.txt".into(), Expect::File(pattern(10, 700))),
        ("mntr-rename/a.txt".into(), Expect::Absent),
        ("mntr-rename/b.txt".into(), Expect::Absent),
        ("mntr-rename/sub/moved.txt".into(), Expect::File(b"alpha".to_vec())),
        ("mntr-rename/doc.txt".into(), Expect::File(pattern(8, 12_345))),
        ("mntr-rename/doc.txt.sb-1234".into(), Expect::Absent),
        ("mntr-rename/outer".into(), Expect::Absent),
        ("mntr-rename/sub/outer-moved/inner/deep.txt".into(), Expect::File(Vec::new())),
        ("mntr-rename/c.txt".into(), Expect::File(b"charlie".to_vec())),
        ("mntr-rename/full".into(), Expect::Absent),
        ("mntr-rename/empty".into(), Expect::Directory),
        ("mntr-rename/empty/x".into(), Expect::File(Vec::new())),
    ])
}

fn read_path(volume: &ntfs::Volume, path: &str) -> ntfs::Result<Option<Vec<u8>>> {
    match volume.resolve(path) {
        Ok(inode) => {
            let size = inode.stream(ntfs::mft::AttributeType::DATA, &[])?.map_or(0, |s| s.size()) as usize;
            let mut content = vec![0u8; size];
            volume.read_data(&inode, &[], 0, &mut content)?;
            Ok(Some(content))
        }
        Err(ntfs::Error::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

fn session(harness: &mut Harness, close: bool) -> Outcome<Expectation> {
    let fingerprint = harness.volume.journal_fingerprint()?;
    harness.apply("mark open", true, |v| v.mark_open(fingerprint))?;
    if !harness.volume.is_dirty()? {
        harness.fail("session open left the volume clean".into());
    }
    let root = root(harness)?;
    let file = harness.apply("create in session", true, |v| v.create(root, "mntr-session.txt", Kind::File))?;
    harness.apply("write in session", true, |v| v.write(file, 0, b"session"))?;
    if close {
        harness.apply("mark closed", true, |v| v.mark_closed(false))?;
        if harness.volume.is_dirty()? {
            harness.fail("session close left the volume dirty".into());
        }
        let reopened = harness.volume.begin_session()?;
        if reopened.was_dirty() {
            harness.fail("second session saw a dirty volume".into());
        }
        harness.volume.end_session(&reopened)?;
    }
    Ok(vec![("mntr-session.txt".into(), Expect::File(b"session".to_vec()))])
}

fn recover(harness: &mut Harness, foreign: bool) -> Outcome<Expectation> {
    let opened = harness.volume.begin_session()?;
    let root = root(harness)?;
    let dir = harness.apply("create recover dir", false, |v| v.create(root, "mntr-recover", Kind::Directory))?;
    let keep = harness.apply("create kept", false, |v| v.create(dir, "kept.txt", Kind::File))?;
    harness.apply("write kept", false, |v| v.write(keep, 0, &pattern(9, 20_000)))?;
    for i in 0..40 {
        harness.apply("filler", false, |v| v.create(dir, &name(i), Kind::File))?;
    }
    if foreign {
        harness.volume.end_session(&opened)?;
        harness.apply("windows marks dirty", false, |v| v.mark_open(0))?;
    }
    let crashed_operation = |v: &ntfs::Volume| {
        let doomed = v.create(dir, "doomed.bin", Kind::File)?;
        v.write(doomed, 0, &pattern(10, 300_000))?;
        v.remove(dir, &name(7))?;
        v.rename(dir, &name(8), dir, "renamed.dat", false)
    };
    harness.settle()?;
    harness.volume.transaction(crashed_operation)?;
    let phases = harness.volume.prepare_sync()?;
    let (mut with_leaks, mut withheld_points) = (0, 0);
    for crash_at in 0..=phases.len() {
        let at = format!("recovery after crash at phase {crash_at}/{}", phases.len());
        let overlay = std::sync::Arc::new(ntfs::disk::OverlayDevice::new(harness.device_for_tests()));
        for phase in &phases[..crash_at] {
            for (offset, data) in &phase.writes {
                ntfs::disk::BlockDevice::write_blocks(&*overlay, *offset, data)?;
            }
        }
        let volume = ntfs::Volume::open(overlay)?;
        let before = harness.new_findings(&ntfs::check::check(&volume)?);
        if before.iter().any(|f| f.severity == ntfs::check::Severity::Error) {
            harness.fail(format!("{at}: crash state has errors"));
            continue;
        }
        let session = match volume.begin_session() {
            Ok(s) => s,
            Err(e) => {
                harness.fail(format!("{at}: session refused: {e}"));
                continue;
            }
        };
        let expected_origin = if foreign { ntfs::session::DirtyOrigin::Foreign } else { ntfs::session::DirtyOrigin::InterruptedMntrSession };
        if session.origin != expected_origin {
            harness.fail(format!("{at}: origin {:?}, expected {expected_origin:?}", session.origin));
        }
        volume.end_session(&session)?;
        let after = harness.new_findings(&ntfs::check::check(&volume)?);
        with_leaks += usize::from(!before.is_empty());
        withheld_points += usize::from(session.left_for_chkdsk > 0);
        let destructive = |f: &ntfs::check::Finding| matches!(f.repair, Some(ntfs::check::Repair::Orphan { .. } | ntfs::check::Repair::DropName { .. }));
        let leftover_ok = after.iter().all(|f| foreign && destructive(f));
        if !leftover_ok {
            for f in after.iter().filter(|f| !(foreign && destructive(f))).take(3) {
                harness.fail(format!("{at}: after recovery: {:?} [{}] {}", f.severity, f.check, f.message));
            }
        }
        if volume.is_dirty()? != (session.left_for_chkdsk > 0) {
            harness.fail(format!("{at}: dirty={} but {} repairs were left for chkdsk", volume.is_dirty()?, session.left_for_chkdsk));
        }
        if foreign && session.left_for_chkdsk != after.len() {
            harness.fail(format!("{at}: {} withheld but {} remain", session.left_for_chkdsk, after.len()));
        }
    }
    println!("recovery                {} crash points, {with_leaks} leaked, {withheld_points} left orphans for chkdsk", phases.len() + 1);
    harness.volume.sync()?;
    let last = harness.volume.begin_session()?;
    harness.volume.end_session(&last)?;
    Ok(vec![
        ("mntr-recover/kept.txt".into(), Expect::File(pattern(9, 20_000))),
        ("mntr-recover/doomed.bin".into(), Expect::File(pattern(10, 300_000))),
        (format!("mntr-recover/{}", name(7)), Expect::Absent),
        ("mntr-recover/renamed.dat".into(), Expect::File(Vec::new())),
    ])
}

fn refuses_writes(harness: &mut Harness, situation: &str) -> Outcome<()> {
    match harness.volume.begin_session() {
        Err(ntfs::Error::ReadOnly(reason)) => println!("refused ({situation})  {reason}"),
        other => harness.fail(format!("{situation}: expected a read-only refusal, got {other:?}")),
    }
    if harness.volume.is_dirty()? {
        harness.fail(format!("{situation}: refusal still marked the volume dirty"));
    }
    Ok(())
}

fn health_gates(harness: &mut Harness) -> Outcome<Expectation> {
    let root = root(harness)?;
    let hiberfil = harness.apply("create hiberfil", false, |v| v.create(root, "hiberfil.sys", Kind::File))?;
    let mut header = vec![0u8; 8192];
    header[..4].copy_from_slice(b"HIBR");
    harness.apply("hibernate", false, |v| v.write(hiberfil, 0, &header))?;
    refuses_writes(harness, "hibernated")?;
    harness.apply("short hiberfil", false, |v| v.truncate(hiberfil, 1000))?;
    refuses_writes(harness, "short hiberfil")?;
    harness.apply("resumed", false, |v| v.write(hiberfil, 0, &vec![0u8; 8192]))?;
    let opened = harness.volume.begin_session()?;
    harness.volume.end_session(&opened)?;

    let log = harness.volume.inode(ntfs::mft::well_known::LOG_FILE)?.base.reference();
    let cases: [(&str, u16, u16, u16, bool); 4] =
        [("unmounted cleanly", 1, 0xFFFF, 0, true), ("flagged clean", 1, 0, 0x0002, true), ("unreplayed journal", 1, 0, 0, false), ("fast startup", 2, 0, 0x0002, false)];
    for (situation, major, in_use, flags, writable) in cases {
        let pages = [restart_page(major, 10, in_use, flags)?, restart_page(major, 20, in_use, flags)?].concat();
        harness.apply(situation, false, |v| v.write(log, 0, &pages))?;
        if writable {
            let opened = harness.volume.begin_session()?;
            harness.volume.end_session(&opened)?;
        } else {
            refuses_writes(harness, situation)?;
        }
    }
    harness.apply("empty journal", false, |v| v.write(log, 0, &vec![0xFF; 8192]))?;
    let opened = harness.volume.begin_session()?;
    harness.volume.end_session(&opened)?;
    Ok(vec![("hiberfil.sys".into(), Expect::File(vec![0u8; 8192]))])
}

fn restart_page(major: u16, lsn: u64, in_use: u16, flags: u16) -> Outcome<Vec<u8>> {
    let mut page = vec![0u8; 4096];
    page[..4].copy_from_slice(b"RSTR");
    page[0x04..0x06].copy_from_slice(&0x1Eu16.to_le_bytes());
    page[0x06..0x08].copy_from_slice(&9u16.to_le_bytes());
    page[0x10..0x14].copy_from_slice(&4096u32.to_le_bytes());
    page[0x14..0x18].copy_from_slice(&4096u32.to_le_bytes());
    page[0x18..0x1A].copy_from_slice(&0x30u16.to_le_bytes());
    page[0x1A..0x1C].copy_from_slice(&(if major == 1 { 1u16 } else { 0 }).to_le_bytes());
    page[0x1C..0x1E].copy_from_slice(&major.to_le_bytes());
    page[0x30..0x38].copy_from_slice(&lsn.to_le_bytes());
    page[0x38..0x3A].copy_from_slice(&1u16.to_le_bytes());
    page[0x3C..0x3E].copy_from_slice(&in_use.to_le_bytes());
    page[0x3E..0x40].copy_from_slice(&flags.to_le_bytes());
    ntfs::disk::protect_fixups(&mut page)?;
    Ok(page)
}
