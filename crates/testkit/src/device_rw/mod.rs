use std::collections::BTreeMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use mntr_fs::{Filesystem, ItemId, Kind, Mode, XattrPolicy};
use ntfs::Volume;
use ntfs::check::check;
use ntfs::disk::{Access, FileDevice};

const FOLDER: &str = ".ntfs_bridge_rw_test";
const CROWD: &str = "many";
const CROWD_SIZE: usize = 300;
const CHUNK: usize = 1 << 20;
const BIG: &str = "big.bin";
const BIG_LEN: usize = 64 * CHUNK + 123;
const PATCH_AT: usize = 10 * CHUNK + 7;
const PATCH_LEN: usize = 5000;
const SMALL_BEFORE: &str = "small.txt";
const SMALL_AFTER: &str = "renamed small.txt";
const XATTR_NAME: &str = "com.example.mntr";
const XATTR_VALUE: &[u8] = b"hello from mntr";

const FILES: [(&str, usize, u64); 5] = [("empty.txt", 0, 1), (SMALL_BEFORE, 700, 2), ("Ünïcödé café – 한글 ✓.txt", 4097, 3), ("colon: question? star*.txt", 100, 4), (BIG, BIG_LEN, 5)];

fn pattern(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        })
        .collect()
}

fn during<T>(label: &str, outcome: mntr_fs::FsResult<T>) -> Result<T, String> {
    outcome.map_err(|e| format!("{label}: {e}"))
}

fn crowd_name(index: usize) -> String {
    format!("file-{index:04}.txt")
}

fn expected() -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = FILES.iter().map(|&(name, len, seed)| (name.to_string(), pattern(seed, len))).collect();
    for (name, content) in &mut files {
        if name == BIG {
            content[PATCH_AT..PATCH_AT + PATCH_LEN].copy_from_slice(&pattern(6, PATCH_LEN));
        }
        if name == SMALL_BEFORE {
            *name = SMALL_AFTER.to_string();
        }
    }
    files.extend((0..CROWD_SIZE).map(|i| (format!("{CROWD}/{}", crowd_name(i)), pattern(1000 + i as u64, 64))));
    files
}

fn open(device: &Path, writable: bool) -> std::io::Result<FileDevice> {
    let access = match (writable, device.starts_with("/dev")) {
        (false, _) => Access::ReadOnly,
        (true, true) => Access::WriteDevice,
        (true, false) => Access::WriteImage,
    };
    FileDevice::open(device, access)
}

fn mount(device: &Path) -> Result<Filesystem, Box<dyn std::error::Error>> {
    let (fs, report) = Filesystem::mount(Arc::new(open(device, true)?), Mode::ReadWrite)?;
    if !report.writable {
        return Err(format!("volume refused read-write: {:?}", report.reason).into());
    }
    println!("mounted read-write      repaired {}, left for chkdsk {}", report.repaired, report.left_for_chkdsk);
    Ok(fs)
}

fn list(fs: &Filesystem, directory: ItemId) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut names = Vec::new();
    let mut cookie = 0;
    loop {
        let (entries, _) = fs.read_directory(directory, cookie, 256)?;
        let Some(last) = entries.last() else { return Ok(names) };
        cookie = last.cookie;
        names.extend(entries.into_iter().map(|e| e.name));
    }
}

pub fn run(device: PathBuf, step: &str, extra: Option<PathBuf>) -> Result<bool, Box<dyn std::error::Error>> {
    match (step, extra) {
        ("create", None) => create(&device),
        ("verify", Some(mount_point)) => verify(&mount_point),
        ("remove", Some(baseline)) => remove(&device, &baseline),
        ("identify", Some(baseline)) => identify(&device, &baseline, false),
        ("identify-unchanged", Some(baseline)) => identify(&device, &baseline, true),
        _ => Err("usage: device-rw <device> create | verify <mount point> | remove <baseline image> | identify[-unchanged] <baseline image>".into()),
    }
}

fn create(device: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let started = Instant::now();
    let fs = mount(device)?;
    let root = fs.root()?;
    let folder = fs.create(root, FOLDER, Kind::Directory)?.id;
    for &(name, len, seed) in &FILES {
        let file = during(&format!("create {name}"), fs.create(folder, name, Kind::File))?.id;
        let content = pattern(seed, len);
        for (index, chunk) in content.chunks(CHUNK).enumerate() {
            during(&format!("write {name} chunk {index}"), fs.write(file, (index * CHUNK) as u64, chunk))?;
        }
    }
    let big = fs.lookup(folder, BIG)?.id;
    during("patch big.bin", fs.write(big, PATCH_AT as u64, &pattern(6, PATCH_LEN)))?;
    during("rename small.txt", fs.rename(folder, SMALL_BEFORE, folder, SMALL_AFTER, false))?;
    let small = fs.lookup(folder, SMALL_AFTER)?.id;
    during("set xattr", fs.set_xattr(small, XATTR_NAME, XATTR_VALUE, XattrPolicy::CreateOnly))?;
    let crowd = fs.create(folder, CROWD, Kind::Directory)?.id;
    for i in 0..CROWD_SIZE {
        let file = fs.create(crowd, &crowd_name(i), Kind::File)?.id;
        fs.write(file, 0, &pattern(1000 + i as u64, 64))?;
    }
    fs.sync()?;
    let written = started.elapsed().as_secs_f64();

    let mut mismatches = 0;
    let mut bytes = 0;
    for (path, content) in expected() {
        let (directory, name) = match path.split_once('/') {
            Some((_, name)) => (crowd, name.to_string()),
            None => (folder, path.clone()),
        };
        let attributes = fs.lookup(directory, &name)?;
        let mut read = vec![0u8; content.len()];
        let got = fs.read(attributes.id, 0, &mut read)?;
        if got != content.len() || read != content || attributes.size != content.len() as u64 {
            mismatches += 1;
            println!("engine mismatch         {path}");
        }
        bytes += content.len();
    }
    let xattr_ok = fs.xattr(small, XATTR_NAME)? == XATTR_VALUE;
    let listed = (list(&fs, folder)?.len(), list(&fs, crowd)?.len());
    fs.unmount()?;
    println!("created                 {} files, {} bytes in {written:.1}s", expected().len(), bytes);
    println!("engine read-back        {mismatches} mismatches, xattr {}, listed {} + {}", if xattr_ok { "ok" } else { "WRONG" }, listed.0, listed.1);
    let health = Volume::open(Arc::new(open(device, false)?))?.health()?;
    println!("after unmount           dirty flag {}, writable {:?}", health.dirty, health.writable());
    Ok(mismatches == 0 && xattr_ok && listed == (FILES.len() + 1, CROWD_SIZE) && !health.dirty)
}

fn apple_xattr(path: &Path) -> Option<Vec<u8>> {
    unsafe extern "C" {
        fn getxattr(path: *const i8, name: *const i8, value: *mut u8, size: usize, position: u32, options: i32) -> isize;
    }
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let name = CString::new(XATTR_NAME).ok()?;
    let mut value = vec![0u8; 256];
    let got = unsafe { getxattr(path.as_ptr(), name.as_ptr(), value.as_mut_ptr(), value.len(), 0, 0) };
    (got >= 0).then(|| value[..got as usize].to_vec())
}

fn verify(mount_point: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let folder = mount_point.join(FOLDER);
    let mut mismatches = 0;
    let mut bytes = 0;
    for (path, content) in expected() {
        match std::fs::read(folder.join(&path)) {
            Ok(read) if read == content => bytes += read.len(),
            Ok(read) => {
                mismatches += 1;
                println!("macOS mismatch          {path}: {} bytes read, {} expected", read.len(), content.len());
            }
            Err(e) => {
                mismatches += 1;
                println!("macOS cannot read       {path}: {e}");
            }
        }
    }
    let listed = (std::fs::read_dir(&folder)?.count(), std::fs::read_dir(folder.join(CROWD))?.count());
    let xattr = apple_xattr(&folder.join(SMALL_AFTER));
    println!("macOS driver read-back  {} files, {bytes} bytes, {mismatches} mismatches", expected().len());
    println!("macOS driver listing    {} + {} entries, xattr {}", listed.0, listed.1, if xattr.as_deref() == Some(XATTR_VALUE) { "ok" } else { "WRONG" });
    Ok(mismatches == 0 && listed == (FILES.len() + 1, CROWD_SIZE) && xattr.as_deref() == Some(XATTR_VALUE))
}

struct Fingerprint {
    free_clusters: u64,
    owned: BTreeMap<u64, u64>,
    records_in_use: u64,
    root_names: Vec<String>,
    root_streams: Vec<String>,
}

fn fingerprint(device: Arc<FileDevice>) -> Result<Fingerprint, Box<dyn std::error::Error>> {
    let volume = Volume::open(device.clone())?;
    let records_in_use = (0..volume.record_count()).filter(|&n| volume.record(n).is_ok_and(|r| r.in_use())).count() as u64;
    let free_clusters = volume.free_clusters_now()?;
    let owned = owned_clusters(&volume)?;
    let (fs, _) = Filesystem::mount(device, Mode::ReadOnly)?;
    let root_names = list(&fs, fs.root()?)?;
    let root_streams = fs.xattr_names(fs.root()?)?;
    Ok(Fingerprint { free_clusters, owned, records_in_use, root_names, root_streams })
}

fn owned_clusters(volume: &Volume) -> Result<BTreeMap<u64, u64>, Box<dyn std::error::Error>> {
    let mut owned = BTreeMap::new();
    for number in 0..volume.record_count() {
        let Ok(record) = volume.record(number) else { continue };
        if !record.in_use() || record.is_extension() {
            continue;
        }
        let inode = volume.inode(number)?;
        let mut clusters = 0;
        for record in std::iter::once(&inode.base).chain(&inode.extensions) {
            for attribute in record.attributes().flatten().filter(|a| !a.is_resident()) {
                clusters += attribute.non_resident()?.runs.iter().filter(|r| r.lcn.is_some()).map(|r| r.length).sum::<u64>();
            }
        }
        owned.insert(number, clusters);
    }
    Ok(owned)
}

fn identify(device: &Path, baseline: &Path, unchanged: bool) -> Result<bool, Box<dyn std::error::Error>> {
    let (now, then) = (Volume::open(Arc::new(open(device, false)?))?, Volume::open(Arc::new(open(baseline, false)?))?);
    let same_volume =
        now.boot.serial == then.boot.serial && now.boot.total_sectors == then.boot.total_sectors && now.record_count() == then.record_count() && now.health()?.label == then.health()?.label;
    println!("same volume as the copy {same_volume}");
    if !unchanged {
        return Ok(same_volume);
    }
    let (now, then) = (fingerprint(Arc::new(open(device, false)?))?, fingerprint(Arc::new(open(baseline, false)?))?);
    let untouched = now.free_clusters == then.free_clusters && now.owned == then.owned && now.records_in_use == then.records_in_use && now.root_names == then.root_names;
    println!("unchanged since copy    {untouched}");
    Ok(same_volume && untouched)
}

fn remove_all_in(fs: &Filesystem, directory: ItemId) -> Result<usize, Box<dyn std::error::Error>> {
    let names = list(fs, directory).map_err(|e| format!("list: {e}"))?;
    for name in &names {
        if fs.lookup(directory, name)?.kind == Kind::Directory {
            let inner = fs.lookup(directory, name)?.id;
            remove_all_in(fs, inner)?;
        }
        during(&format!("remove {name}"), fs.remove(directory, name))?;
    }
    Ok(names.len())
}

fn remove(device: &Path, baseline: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let fs = mount(device)?;
    let root = fs.root()?;
    match fs.lookup(root, FOLDER) {
        Ok(folder) => {
            let removed = remove_all_in(&fs, folder.id)?;
            during("remove the test folder", fs.remove(root, FOLDER))?;
            println!("removed                 test folder with {removed} top-level entries");
        }
        Err(mntr_fs::FsError::NotFound) => println!("removed                 nothing: the test folder does not exist"),
        Err(e) => return Err(format!("find the test folder: {e}").into()),
    }
    during("unmount", fs.unmount())?;

    let before_device = Arc::new(open(baseline, false)?);
    let after_device = Arc::new(open(device, false)?);
    let before = check(&Volume::open(before_device.clone())?)?;
    let after_volume = Volume::open(after_device.clone())?;
    let after = check(&after_volume)?;
    let health = after_volume.health()?;
    let fresh = after.findings_absent_from(&before);
    for finding in &fresh {
        println!("new finding             {:?} {}", finding.severity, finding.check);
    }
    let (was, now) = (fingerprint(before_device)?, fingerprint(after_device)?);
    println!("checker                 {} errors, {} new findings vs the pre-test copy", after.errors(), fresh.len());
    println!("free clusters           {} before, {} after", was.free_clusters, now.free_clusters);
    let mut owned_change: i64 = 0;
    for number in was.owned.keys().chain(now.owned.keys()).collect::<std::collections::BTreeSet<_>>() {
        let (before, after) = (was.owned.get(number).copied().unwrap_or(0), now.owned.get(number).copied().unwrap_or(0));
        if before != after {
            println!("clusters owned          record {number}: {before} before, {after} after");
            owned_change += after as i64 - before as i64;
        }
    }
    let accounted = was.free_clusters as i64 - now.free_clusters as i64 == owned_change;
    println!("free-space change       {} clusters, fully accounted by owners {accounted}", now.free_clusters as i64 - was.free_clusters as i64);
    println!("MFT records in use      {} before, {} after", was.records_in_use, now.records_in_use);
    println!("root folder             {} entries before, {} after, identical names {}", was.root_names.len(), now.root_names.len(), was.root_names == now.root_names);
    println!("root named streams      {} before, {} after, identical {}", was.root_streams.len(), now.root_streams.len(), was.root_streams == now.root_streams);
    println!("after unmount           dirty flag {}, writable {:?}", health.dirty, health.writable());
    Ok(fresh.is_empty() && was.root_streams == now.root_streams && after.errors() == 0 && accounted && was.records_in_use == now.records_in_use && was.root_names == now.root_names && !health.dirty)
}
