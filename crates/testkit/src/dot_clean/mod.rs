use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use mntr_fs::{Filesystem, FsError, ItemId, Kind, Mode, XattrPolicy};
use mntr_nfs::dotclean::{self, Report};
use ntfs::Volume;
use ntfs::check::check;
use ntfs::disk::{Access, FileDevice};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../nfs/src/appledouble/fixtures/{name}.bin", env!("CARGO_MANIFEST_DIR"))).expect("AppleDouble fixture")
}

fn file(fs: &Filesystem, directory: ItemId, name: &str, bytes: &[u8]) -> Result<ItemId, Box<dyn std::error::Error>> {
    let id = fs.create(directory, name, Kind::File)?.id;
    fs.write(id, 0, bytes)?;
    Ok(id)
}

fn fill_record(fs: &Filesystem, id: ItemId) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut names = Vec::new();
    loop {
        let name = format!("f{:02}", names.len());
        match fs.set_xattr(id, &name, b"x", XattrPolicy::CreateOnly) {
            Ok(()) => names.push(name),
            Err(FsError::NoSpace(_)) => return Ok(names),
            Err(e) => return Err(e.into()),
        }
    }
}

pub fn plant(source: PathBuf, target: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    Command::new("cp").arg("-c").arg(&source).arg(&target).status()?;
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&target, Access::WriteImage)?), Mode::ReadWrite)?;
    let root = fs.root()?;
    let folder = fs.create(root, "dot clean test", Kind::Directory)?.id;
    file(&fs, folder, "a clip.mp4", b"video a")?;
    file(&fs, folder, "._a clip.mp4", &fixture("user"))?;
    file(&fs, folder, "b.mp4", b"video b")?;
    file(&fs, folder, "._b.mp4", &fixture("finder"))?;
    file(&fs, folder, "._orphan.mp4", &fixture("user"))?;
    let sub = fs.create(folder, "sub", Kind::Directory)?.id;
    file(&fs, sub, "c.mp4", b"video c")?;
    file(&fs, sub, "._c.mp4", &fixture("tags"))?;
    file(&fs, folder, "r.mp4", b"video r")?;
    file(&fs, folder, "._r.mp4", &fixture("rsrc"))?;
    let full = file(&fs, folder, "full record.txt", b"no room left")?;
    fill_record(&fs, full)?;
    fs.unmount()?;
    println!("planted real '._' files in {}", target.display());
    Ok(true)
}

pub fn run(source: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let image = PathBuf::from(format!("target/scratch/dot-clean-{}.img", std::process::id()));
    Command::new("cp").arg("-c").arg(&source).arg(&image).status()?;
    let baseline = check(&Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?)?;
    let (fs, _) = Filesystem::mount(Arc::new(FileDevice::open(&image, Access::WriteImage)?), Mode::ReadWrite)?;
    let root = fs.root()?;
    let folder = fs.create(root, "dc", Kind::Directory)?.id;
    let a = file(&fs, folder, "a.mp4", b"video a")?;
    file(&fs, folder, "._a.mp4", &fixture("user"))?;
    let b = file(&fs, folder, "b.mp4", b"video b")?;
    file(&fs, folder, "._b.mp4", &fixture("finder"))?;
    let c = file(&fs, folder, "c.mp4", b"video c")?;
    file(&fs, folder, "._c.mp4", &fixture("rsrc"))?;
    let d = file(&fs, folder, "d.mp4", b"video d")?;
    fs.set_xattr(d, "com.example.colour", b"red", XattrPolicy::CreateOnly)?;
    file(&fs, folder, "._d.mp4", &fixture("user"))?;
    file(&fs, folder, "._orphan.mp4", &fixture("user"))?;
    file(&fs, folder, "bad.mp4", b"video bad")?;
    file(&fs, folder, "._bad.mp4", b"not appledouble at all")?;
    file(&fs, folder, "partial.mp4", b"video partial")?;
    let mut partial = fixture("user");
    partial[26 + 12..26 + 16].copy_from_slice(&4u32.to_be_bytes());
    file(&fs, folder, "._partial.mp4", &partial)?;
    let clash = file(&fs, folder, "clash.mp4", b"video clash")?;
    fs.set_xattr(clash, "com.example.colour", b"green", XattrPolicy::CreateOnly)?;
    file(&fs, folder, "._clash.mp4", &fixture("user"))?;
    let modified_before = fs.attributes(a)?.modified;
    std::thread::sleep(std::time::Duration::from_millis(20));
    let sub = fs.create(folder, "sub", Kind::Directory)?.id;
    let e = file(&fs, sub, "e.mp4", b"video e")?;
    file(&fs, sub, "._e.mp4", &fixture("tags"))?;
    file(&fs, folder, "._sub", &fixture("finder"))?;
    let full = file(&fs, folder, "full.mp4", b"video full")?;
    let filled = fill_record(&fs, full)?;
    file(&fs, folder, "._full.mp4", &fixture("user"))?;

    let mut shallow = Report::default();
    dotclean::clean(&fs, folder, false, &|| false, &mut shallow)?;
    let mut deep = Report::default();
    dotclean::clean(&fs, folder, true, &|| false, &mut deep)?;
    let mut checks: Vec<(&str, bool)> = Vec::new();
    let xattr = |id, name: &str| fs.xattr(id, name).ok();
    checks.push(("user attribute merged", xattr(a, "com.example.colour").as_deref() == Some(&b"blue"[..])));
    checks.push(("provenance merged", xattr(a, "com.apple.provenance").is_some()));
    checks.push(("FinderInfo merged", xattr(b, "com.apple.FinderInfo").is_some_and(|v| v.starts_with(b"TEXTttxt"))));
    checks.push(("resource fork merged", xattr(c, "com.apple.ResourceFork").map(|v| v.len()) == Some(3000)));
    checks.push(("'._' that disagrees with an existing attribute left alone", xattr(d, "com.example.colour").as_deref() == Some(&b"red"[..]) && xattr(d, "com.apple.provenance").is_none()));
    checks.push(("modified time of the file unchanged", fs.attributes(a)?.modified == modified_before));
    checks.push(("partly understood '._' left alone", xattr(fs.lookup(folder, "partial.mp4")?.id, "com.example.colour").is_none()));
    checks.push(("disagreeing '._' left alone, file keeps its value", xattr(clash, "com.example.colour").as_deref() == Some(&b"green"[..]) && xattr(clash, "com.apple.provenance").is_none()));
    checks.push(("subfolder only with recursion", xattr(e, "com.apple.metadata:_kMDItemUserTags").is_some() && shallow.merged == 4 && deep.merged == 1));
    checks.push(("folder's own '._' merged into the folder", xattr(sub, "com.apple.FinderInfo").is_some_and(|v| v.starts_with(b"TEXTttxt"))));
    let left: Vec<String> = fs.read_directory_after(folder, None, 100)?.0.into_iter().map(|e| e.name).filter(|n| n.starts_with("._")).collect();
    checks.push(("only the orphan, the clash, the not-understood and the full record's '._' remain", left == ["._bad.mp4", "._clash.mp4", "._d.mp4", "._full.mp4", "._orphan.mp4", "._partial.mp4"]));
    checks.push(("a full record keeps its '._' and gets no partial attributes", fs.xattr_names(full)? == filled));
    checks.push(("report counts", shallow.orphans == 1 && shallow.malformed == 2 && shallow.conflicts == 2 && shallow.no_room == 1 && shallow.failed == 0));
    let mut stopped = Report::default();
    dotclean::clean(&fs, folder, true, &|| true, &mut stopped)?;
    checks.push(("stops when asked", stopped.stopped_early && stopped.merged == 0));
    fs.unmount()?;
    let fresh = check(&Volume::open(Arc::new(FileDevice::open(&image, Access::ReadOnly)?))?)?.findings_absent_from(&baseline).len();
    checks.push(("checker finds nothing new", fresh == 0));
    println!("shallow: {shallow}");
    println!("deep:    {deep}");
    for (label, passed) in &checks {
        println!("{}  {label}", if *passed { "ok  " } else { "FAIL" });
    }
    let _ = std::fs::remove_file(&image);
    Ok(checks.iter().all(|(_, passed)| *passed))
}
