use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use mntr_fs::{Filesystem, FsError, ItemId, Kind, Mode, NewTimes, Timestamp, XattrPolicy};
use ntfs::Volume;
use ntfs::check::check;
use ntfs::disk::{Access, FileDevice};

use crate::apple::AppleMount;

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

struct Smoke {
    failures: Vec<String>,
}

impl Smoke {
    fn expect(&mut self, what: &str, holds: bool) {
        if !holds {
            self.failures.push(what.to_string());
        }
    }
}

fn pattern(seed: u64, len: usize) -> Vec<u8> {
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

const FINDER_INFO: &str = "com.apple.FinderInfo";
const BIG_XATTR: &str = "org.mntr.big";
const SPECIAL_NAME: &str = "what? <a|b> \"c\" *d* end.";

pub fn run(fixture: PathBuf) -> Outcome<bool> {
    let started = Instant::now();
    let image = Path::new("target/scratch/fs-smoke.img").to_path_buf();
    let _ = std::fs::remove_file(&image);
    if !Command::new("cp").arg("-c").arg(&fixture).arg(&image).status()?.success() {
        return Err("clone failed".into());
    }
    let baseline = check(&Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?)?;
    let mut smoke = Smoke { failures: Vec::new() };
    let (fs, report) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::WriteImage)?), Mode::ReadWrite)?;
    println!("mounted                 writable={} reason={:?}", report.writable, report.reason);
    let space_before = fs.space()?;
    let root = fs.root()?;
    let dir = fs.create(root, "mntr-fs", Kind::Directory)?;
    smoke.expect("new directory is a directory", dir.kind == Kind::Directory && dir.parent == root);
    smoke.expect("duplicate create refused", matches!(fs.create(root, "MNTR-FS", Kind::Directory), Err(FsError::Exists)));

    let file = fs.create(dir.id, "content.bin", Kind::File)?;
    let content = pattern(7, 300_000);
    for (i, chunk) in content.chunks(65_536).enumerate() {
        fs.write(file.id, (i * 65_536) as u64, chunk)?;
    }
    let mut back = vec![0u8; content.len()];
    let read = fs.read(file.id, 0, &mut back)?;
    smoke.expect("content reads back", read == content.len() && back == content);
    smoke.expect("size attribute", fs.attributes(file.id)?.size == content.len() as u64);

    let finder_info = pattern(11, 32);
    let big = pattern(13, 5_000);
    fs.set_xattr(file.id, FINDER_INFO, &finder_info, XattrPolicy::CreateOnly)?;
    fs.set_xattr(file.id, BIG_XATTR, &pattern(17, 900), XattrPolicy::Either)?;
    fs.set_xattr(file.id, BIG_XATTR, &big, XattrPolicy::ReplaceOnly)?;
    fs.set_xattr(file.id, "org.mntr.gone", b"bye", XattrPolicy::Either)?;
    fs.remove_xattr(file.id, "org.mntr.gone")?;
    smoke.expect("create-only xattr refuses existing", matches!(fs.set_xattr(file.id, FINDER_INFO, &[0; 32], XattrPolicy::CreateOnly), Err(FsError::Exists)));
    smoke.expect("replace-only xattr refuses missing", matches!(fs.set_xattr(file.id, "org.mntr.none", b"x", XattrPolicy::ReplaceOnly), Err(FsError::NoAttribute)));
    smoke.expect("missing xattr", matches!(fs.xattr(file.id, "org.mntr.gone"), Err(FsError::NoAttribute)));
    smoke.expect("xattr names", fs.xattr_names(file.id)? == vec![FINDER_INFO.to_string(), BIG_XATTR.to_string()]);
    smoke.expect("xattr values", fs.xattr(file.id, FINDER_INFO)? == finder_info && fs.xattr(file.id, BIG_XATTR)? == big);
    smoke.expect("session marker hidden on root", !fs.xattr_names(root)?.iter().any(|n| n.contains("mntr")));

    let special = fs.create(dir.id, SPECIAL_NAME, Kind::File)?;
    fs.write(special.id, 0, b"special")?;
    smoke.expect("special name looks up", fs.lookup(dir.id, SPECIAL_NAME)?.id == special.id);

    let listing = fs.create(dir.id, "listing", Kind::Directory)?;
    let wanted: BTreeSet<String> = (0..50).map(|i| format!("entry-{i:03}")).collect();
    for name in &wanted {
        fs.create(listing.id, name, Kind::File)?;
    }
    let mut seen = Vec::new();
    let mut cookie = 0;
    loop {
        let (page, _) = fs.read_directory(listing.id, cookie, 7)?;
        let Some(last) = page.last() else { break };
        cookie = last.cookie;
        seen.extend(page.into_iter().map(|e| e.name));
    }
    smoke.expect("paged listing returns every entry once", seen.len() == wanted.len() && seen.iter().cloned().collect::<BTreeSet<_>>() == wanted);
    let (root_page, _) = fs.read_directory(root, 0, 10_000)?;
    smoke.expect("root hides metafiles", !root_page.iter().any(|e| e.name.starts_with('$') && e.id.0 & 0xFFFF_FFFF_FFFF < 16));

    fs.rename(listing.id, "entry-000", dir.id, "moved", false)?;
    fs.remove(listing.id, "entry-001")?;
    smoke.expect("renamed is found", fs.lookup(dir.id, "moved").is_ok());
    smoke.expect("removed is gone", matches!(fs.lookup(listing.id, "entry-001"), Err(FsError::NotFound)));
    let stamp = Timestamp::from_unix_nanos(1_600_000_000_000_000_000);
    let touched = fs.set_times(special.id, NewTimes { modified: Some(stamp), ..Default::default() })?;
    smoke.expect("modified time set", touched.modified == stamp);

    concurrency(&fs, dir.id, &mut smoke)?;
    reuse_freed_space(&fs, dir.id, &mut smoke)?;
    std::thread::sleep(Duration::from_millis(1_600));
    let space_after = fs.space()?;
    println!("space                   {} -> {} free clusters", space_before.free_clusters, space_after.free_clusters);
    fs.unmount()?;

    let volume = Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?;
    let report = check(&volume)?;
    let fresh = report.findings_absent_from(&baseline);
    smoke.expect("check is clean after unmount", fresh.is_empty());
    for finding in fresh.iter().take(5) {
        smoke.failures.push(format!("final: {:?} [{}] {}", finding.severity, finding.check, finding.message));
    }
    smoke.expect("dirty flag cleared", !volume.is_dirty()?);

    let mount = AppleMount::read_only(&image)?;
    smoke.expect("apple reads content", std::fs::read(mount.path("mntr-fs/content.bin"))? == content);
    smoke.expect("apple reads special name", std::fs::read(mount.path(&format!("mntr-fs/{}", ntfs::interop::mac_to_disk(SPECIAL_NAME))))? == b"special");
    smoke.expect("apple hides the AFP_AfpInfo stream", !apple_names(&mount.path("mntr-fs/content.bin"))?.iter().any(|n| n.starts_with("AFP_")));
    smoke.expect("apple sees big xattr", apple_xattr(&mount.path("mntr-fs/content.bin"), BIG_XATTR)?.as_deref() == Some(&big[..]));
    smoke.expect("apple sees moved", mount.path("mntr-fs/moved").exists() && !mount.path("mntr-fs/listing/entry-001").exists());
    drop(mount);
    let ntfscat = Command::new("ntfscat").arg("-f").arg(&image).arg("/mntr-fs/content.bin").output()?;
    smoke.expect("ntfs-3g reads content", ntfscat.stdout == content);
    let afp = Command::new("ntfscat").args(["-f", "-a", "0x80", "-n", "AFP_AfpInfo"]).arg(&image).arg("/mntr-fs/content.bin").output()?;
    smoke.expect("ntfs-3g reads FinderInfo inside AFP_AfpInfo", afp.stdout.len() == 60 && afp.stdout[..4] == *b"AFP\0" && afp.stdout[16..48] == finder_info[..]);
    let big_stream = Command::new("ntfscat").args(["-f", "-a", "0x80", "-n", BIG_XATTR]).arg(&image).arg("/mntr-fs/content.bin").output()?;
    smoke.expect("ntfs-3g reads big xattr stream", big_stream.stdout == big);

    println!("failures                {}", smoke.failures.len());
    for failure in &smoke.failures {
        println!("  {failure}");
    }
    println!("time                    {:.1}s", started.elapsed().as_secs_f64());
    Ok(smoke.failures.is_empty())
}

fn apple_names(path: &Path) -> Outcome<Vec<String>> {
    let output = Command::new("xattr").arg(path).output()?;
    Ok(String::from_utf8_lossy(&output.stdout).lines().map(str::to_string).collect())
}

fn apple_xattr(path: &Path, name: &str) -> Outcome<Option<Vec<u8>>> {
    let output = Command::new("xattr").args(["-px", name]).arg(path).output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let hex: String = String::from_utf8_lossy(&output.stdout).split_whitespace().collect();
    Ok(Some((0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap_or(0)).collect()))
}

fn reuse_freed_space(fs: &Filesystem, dir: ItemId, smoke: &mut Smoke) -> Outcome<()> {
    const MARGIN_CLUSTERS: u64 = 64;
    let space = fs.space()?;
    let cluster = space.cluster_size as u64;
    let ballast = fs.create(dir, "ballast.bin", Kind::File)?;
    fs.truncate(ballast.id, (space.free_clusters - MARGIN_CLUSTERS) * cluster)?;
    let chunk = vec![0x5Au8; 1 << 20];
    let mut offset = 0;
    while offset < (space.free_clusters - MARGIN_CLUSTERS) * cluster {
        let length = chunk.len().min(((space.free_clusters - MARGIN_CLUSTERS) * cluster - offset) as usize);
        fs.write(ballast.id, offset, &chunk[..length])?;
        offset += length as u64;
    }
    fs.sync()?;
    let started = Instant::now();
    fs.remove(dir, "ballast.bin")?;
    let free_before_write = fs.space()?.free_clusters;
    let wanted = 4 * MARGIN_CLUSTERS * cluster;
    let after = fs.create(dir, "after-ballast.bin", Kind::File)?;
    let written = fs.write(after.id, 0, &pattern(23, wanted as usize));
    let elapsed = started.elapsed();
    println!(
        "reuse freed space       {} clusters free before write, {} wanted, {:?} after remove: {}",
        free_before_write,
        wanted / cluster,
        elapsed,
        if written.is_ok() { "written" } else { "refused" }
    );
    smoke.expect("freed space is pending when the write starts", free_before_write < wanted / cluster);
    smoke.expect("write right after a remove reuses its space", written.is_ok());
    smoke.expect("reuse happened before the flusher could run", elapsed < Duration::from_millis(900));
    let mut back = vec![0u8; wanted as usize];
    fs.read(after.id, 0, &mut back)?;
    smoke.expect("reused space reads back", back == pattern(23, wanted as usize));
    fs.remove(dir, "after-ballast.bin")?;
    Ok(())
}

fn concurrency(fs: &Filesystem, dir: ItemId, smoke: &mut Smoke) -> Outcome<()> {
    let writing = fs.create(dir, "concurrent", Kind::Directory)?;
    let done = AtomicBool::new(false);
    let reads = AtomicUsize::new(0);
    let errors = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| -> Outcome<()> {
        for reader in 0..4 {
            let (done, reads, errors) = (&done, &reads, &errors);
            scope.spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    let outcome = fs.read_directory(writing.id, 0, 1_000).and_then(|(entries, _)| {
                        for entry in entries.iter().skip(reader * 7).take(20) {
                            let index: u64 = entry.name.trim_start_matches("c-").parse().unwrap_or(u64::MAX);
                            let attributes = fs.attributes(entry.id)?;
                            let mut buf = vec![0u8; attributes.size as usize];
                            let n = fs.read(entry.id, 0, &mut buf)?;
                            if n != buf.len() || !(buf.is_empty() || buf == pattern(index, 3_000)) {
                                return Err(FsError::Io(format!("{} read {} bytes that are neither empty nor its content", entry.name, n)));
                            }
                        }
                        Ok(entries.len())
                    });
                    match outcome {
                        Ok(_) => {
                            reads.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(FsError::Stale) | Err(FsError::NotFound) => {}
                        Err(e) => errors.lock().unwrap().push(e.to_string()),
                    }
                }
            });
        }
        for i in 0..200 {
            let file = fs.create(writing.id, &format!("c-{i:04}"), Kind::File)?;
            fs.write(file.id, 0, &pattern(i, 3_000))?;
            if i % 3 == 0 {
                fs.remove(writing.id, &format!("c-{i:04}"))?;
            }
        }
        done.store(true, Ordering::Relaxed);
        Ok(())
    })?;
    let errors = errors.into_inner().unwrap();
    println!("concurrent reads        {} passes, {} errors", reads.load(Ordering::Relaxed), errors.len());
    for e in errors.iter().take(5) {
        smoke.failures.push(format!("reader: {e}"));
    }
    let (left, _) = fs.read_directory(writing.id, 0, 1_000)?;
    smoke.expect("concurrent directory has 133 files", left.len() == 133);
    Ok(())
}
