use ntfs::check::Severity;

use crate::errors::FsResult;
use crate::mount::Filesystem;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CheckSummary {
    pub errors: u64,
    pub leaks: u64,
    pub notes: u64,
}

impl Filesystem {
    pub fn check(&self) -> FsResult<CheckSummary> {
        let _reader = self.shared.read();
        let report = ntfs::check::check(&self.shared.volume)?;
        let mut summary = CheckSummary::default();
        for finding in &report.findings {
            match finding.severity {
                Severity::Error => summary.errors += 1,
                Severity::Leak => summary.leaks += 1,
                Severity::Note => summary.notes += 1,
            }
        }
        Ok(summary)
    }
}
