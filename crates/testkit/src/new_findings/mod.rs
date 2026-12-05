use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use ntfs::Volume;
use ntfs::check::check;
use ntfs::disk::{Access, FileDevice};

pub fn run(device: PathBuf, baseline: PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    let now = check(&Volume::open(Arc::new(FileDevice::open(&device, Access::ReadOnly)?))?)?;
    let then = check(&Volume::open(Arc::new(FileDevice::open(&baseline, Access::ReadOnly)?))?)?;
    let mut by_check: BTreeMap<String, usize> = BTreeMap::new();
    for finding in now.findings_absent_from(&then) {
        *by_check.entry(format!("{:?} {}", finding.severity, finding.check)).or_default() += 1;
    }
    println!("baseline findings {}  current findings {}  new {}", then.findings.len(), now.findings.len(), by_check.values().sum::<usize>());
    for (kind, count) in &by_check {
        println!("new finding       {count:>6}  {kind}");
    }
    Ok(by_check.is_empty())
}
