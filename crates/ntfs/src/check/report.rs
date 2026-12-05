use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Leak,
    Note,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Repair {
    FreeClusters { lcn: u64, length: u64 },
    ClearRecordBit { record: u64 },
    ReleaseIndexBlock { directory: u64, bit: u64 },
    Orphan { record: u64 },
    DropName { record: u64, parent: u64, name: Vec<u16> },
    SyncDuplicated { record: u64 },
    SyncMirror { record: u64 },
    ReleaseExtension { record: u64, clusters: Vec<(u64, u64)> },
    RaiseAllocated { record: u64, kind: u32, name: Vec<u16> },
}

#[derive(Debug, Clone)]
pub struct Finding {
    pub severity: Severity,
    pub check: &'static str,
    pub message: String,
    pub repair: Option<Repair>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub counters: BTreeMap<&'static str, u64>,
}

const KEEP_PER_CHECK: usize = 25;

impl Report {
    pub fn add(&mut self, severity: Severity, check: &'static str, message: String) {
        *self.counters.entry(check).or_default() += 1;
        self.findings.push(Finding { severity, check, message, repair: None });
    }

    pub fn leak(&mut self, check: &'static str, message: String, repair: Option<Repair>) {
        *self.counters.entry(check).or_default() += 1;
        self.findings.push(Finding { severity: Severity::Leak, check, message, repair });
    }

    pub fn findings_absent_from(&self, baseline: &Report) -> Vec<&Finding> {
        let known: std::collections::HashSet<(&str, &str)> = baseline.findings.iter().map(|f| (f.check, f.message.as_str())).collect();
        self.findings.iter().filter(|f| f.severity != Severity::Note && !known.contains(&(f.check, f.message.as_str()))).collect()
    }

    pub fn count(&mut self, counter: &'static str, by: u64) {
        *self.counters.entry(counter).or_default() += by;
    }

    pub fn errors(&self) -> usize {
        self.findings.iter().filter(|f| f.severity == Severity::Error).count()
    }

    pub fn is_clean(&self) -> bool {
        self.errors() == 0
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (name, value) in &self.counters {
            writeln!(f, "{name:<32} {value}")?;
        }
        let mut sorted: Vec<&Finding> = self.findings.iter().collect();
        sorted.sort_by_key(|x| (x.severity, x.check));
        let mut shown: BTreeMap<&str, usize> = BTreeMap::new();
        for finding in sorted {
            let count = shown.entry(finding.check).or_default();
            *count += 1;
            if *count <= KEEP_PER_CHECK {
                writeln!(f, "{:?} [{}] {}", finding.severity, finding.check, finding.message)?;
            }
        }
        Ok(())
    }
}
