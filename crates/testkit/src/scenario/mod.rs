mod attribute_lists;
mod large_files;
mod oracle;
mod workloads;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;

use ntfs::Volume;
use ntfs::check::{Report, Severity, check};
use ntfs::disk::{Access, BlockDevice, FileDevice, OverlayDevice, Phase};

pub use workloads::Expectation;

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;
type Invariant = Box<dyn Fn(&Volume) -> ntfs::Result<bool> + Send + Sync>;

#[derive(Default)]
struct OpenBatch {
    operations: usize,
    labels: Vec<String>,
    crash_test: bool,
    invariants: Vec<Invariant>,
}

pub struct Harness {
    pub image: PathBuf,
    pub volume: Volume,
    device: Arc<FileDevice>,
    baseline: Report,
    batch_size: usize,
    open: OpenBatch,
    syncs: usize,
    levels_written: usize,
    crash_checks: usize,
    crash_states_with_leaks: usize,
    crash_states_repaired: usize,
    described: bool,
    debug_phases: Vec<Phase>,
    redactions: Vec<(String, String)>,
    pub failures: Vec<String>,
    operations_run: usize,
    pub space_checks: usize,
    pub space_retries: usize,
}

impl Harness {
    fn new(fixture: &Path, name: &str) -> Outcome<Self> {
        let scratch = Path::new("target/scratch");
        std::fs::create_dir_all(scratch)?;
        let image = scratch.join(format!("{name}-{}.img", std::process::id()));
        let _ = std::fs::remove_file(&image);
        let status = Command::new("cp").arg("-c").arg(fixture).arg(&image).status()?;
        if !status.success() {
            return Err(format!("cloning {} failed", fixture.display()).into());
        }
        let device = Arc::new(FileDevice::open(&image, Access::WriteImage)?);
        let volume = Volume::open(device.clone())?;
        volume.set_batch_limits(ntfs::transaction::BatchLimits::unbounded());
        let baseline = check(&volume)?;
        volume.free_clusters_now()?;
        let batch_size = std::env::var("MNTR_BATCH").ok().and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
        Ok(Self {
            image,
            volume,
            device,
            baseline,
            batch_size,
            open: OpenBatch::default(),
            syncs: 0,
            levels_written: 0,
            crash_checks: 0,
            crash_states_with_leaks: 0,
            crash_states_repaired: 0,
            described: false,
            debug_phases: Vec::new(),
            redactions: Vec::new(),
            failures: Vec::new(),
            operations_run: 0,
            space_checks: 0,
            space_retries: 0,
        })
    }

    pub fn apply<T>(&mut self, label: &str, crash_test: bool, operation: impl FnMut(&Volume) -> ntfs::Result<T>) -> Outcome<T> {
        self.batched(label, crash_test, operation, None)
    }

    pub fn apply_with_invariant<T>(
        &mut self,
        label: &str,
        crash_test: bool,
        operation: impl FnMut(&Volume) -> ntfs::Result<T>,
        invariant: impl Fn(&Volume) -> ntfs::Result<bool> + Send + Sync + 'static,
    ) -> Outcome<T> {
        self.settle()?;
        let value = self.batched(label, crash_test, operation, Some(Box::new(invariant)))?;
        self.settle()?;
        Ok(value)
    }

    fn batched<T>(&mut self, label: &str, crash_test: bool, operation: impl FnMut(&Volume) -> ntfs::Result<T>, invariant: Option<Invariant>) -> Outcome<T> {
        let value = self.transact(label, operation)?.map_err(|e| format!("{label}: {e}"))?;
        self.admit(label, crash_test, invariant)?;
        Ok(value)
    }

    fn transact<T>(&mut self, label: &str, mut operation: impl FnMut(&Volume) -> ntfs::Result<T>) -> Outcome<ntfs::Result<T>> {
        let mut outcome = self.volume.transaction(&mut operation);
        if outcome.as_ref().is_err_and(|e| self.volume.sync_would_free_space(e)) {
            self.settle()?;
            self.space_retries += 1;
            outcome = self.volume.transaction(&mut operation);
        }
        self.operations_run += 1;
        let small_bitmap = self.volume.boot.total_clusters() <= 32 << 20;
        if small_bitmap || self.operations_run.is_multiple_of(256) || outcome.is_err() {
            let tracked = self.volume.free_clusters_now()?;
            let counted = self.volume.free_cluster_count()?;
            self.space_checks += 1;
            if tracked != counted {
                self.fail(format!("{label}: free cluster counter {tracked} but bitmap holds {counted} free ({})", if outcome.is_ok() { "committed" } else { "aborted" }));
            }
        }
        Ok(outcome)
    }

    pub fn try_apply<T>(&mut self, label: &str, crash_test: bool, operation: impl FnMut(&Volume) -> ntfs::Result<T>) -> Outcome<ntfs::Result<T>> {
        match self.transact(label, operation)? {
            Ok(value) => {
                self.admit(label, crash_test, None)?;
                Ok(Ok(value))
            }
            Err(e) => Ok(Err(e)),
        }
    }

    pub fn admit(&mut self, label: &str, crash_test: bool, invariant: Option<Invariant>) -> Outcome<()> {
        self.open.operations += 1;
        self.open.labels.push(label.to_string());
        self.open.crash_test |= crash_test;
        self.open.invariants.extend(invariant);
        if self.open.operations >= self.batch_size {
            self.settle()?;
        }
        Ok(())
    }

    pub fn scribble_beyond_valid_data(&mut self, file: ntfs::mft::FileReference) -> Outcome<u64> {
        self.settle()?;
        let inode = self.volume.inode_by_reference(file)?;
        let Some(ntfs::data::Stream::NonResident(layout)) = inode.stream(ntfs::mft::AttributeType::DATA, &[])? else {
            return Err("scribble target is not non-resident".into());
        };
        let cluster = self.volume.cluster_size() as u64;
        let first = layout.initialized_size.div_ceil(cluster) * cluster;
        let mut scribbled = 0;
        for (offset, length) in layout.disk_extents(self.volume.cluster_size(), first, layout.allocated_size - first)? {
            self.device.write_blocks(offset, &vec![0xAB; length as usize])?;
            scribbled += length;
        }
        self.device.flush()?;
        Ok(scribbled)
    }

    pub fn settle(&mut self) -> Outcome<()> {
        let open = std::mem::take(&mut self.open);
        let phases = self.volume.prepare_sync()?;
        if open.crash_test && !phases.is_empty() {
            let label = match open.labels.as_slice() {
                [only] => only.clone(),
                [first, .., last] => format!("batch of {} ({first} .. {last})", open.labels.len()),
                [] => "sync".to_string(),
            };
            let invariant = move |v: &Volume| -> ntfs::Result<bool> {
                for check in &open.invariants {
                    if !check(v)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            };
            self.crash_test(&label, &phases, &invariant)?;
        }
        self.levels_written += self.volume.sync()?;
        self.syncs += 1;
        Ok(())
    }

    fn crash_test(&mut self, label: &str, phases: &[Phase], invariant: &(dyn Fn(&Volume) -> ntfs::Result<bool> + Sync)) -> Outcome<()> {
        self.debug_phases = phases.to_vec();
        let mut seed = 0x9E37_79B9_7F4A_7C15u64 ^ label.len() as u64;
        let units: Vec<Vec<Unit>> = phases.iter().map(|p| units(p).collect()).collect();
        let mut states: Vec<CrashState> = Vec::new();
        for (completed, next) in units.iter().enumerate() {
            states.push(CrashState { at: format!("{label}: crash after {completed}/{} phases", phases.len()), completed, torn: Vec::new() });
            for (description, torn) in torn_subsets(next.len(), &mut seed) {
                let at = format!("{label}: crash after {completed}/{} phases + {description} of {} units", phases.len(), next.len());
                states.push(CrashState { at, completed, torn });
            }
        }
        let device = self.device.clone();
        let baseline = &self.baseline;
        let examined = in_parallel(&states, |state| examine(&device, baseline, &units, state, invariant));
        for (state, result) in states.iter().zip(examined) {
            self.crash_checks += result.checked as usize;
            self.crash_states_with_leaks += result.leaked as usize;
            self.crash_states_repaired += result.repaired as usize;
            if result.errored && std::env::var("MNTR_DEBUG_LEVELS").is_ok() && !self.described {
                self.described = true;
                println!("first error at {}", state.at);
                println!("crash state: {}", self.describe(&state.writes(&units)));
                for (level, phase) in self.debug_phases.clone().iter().enumerate() {
                    println!("level {level}: {}", self.describe(&phase.writes));
                }
            }
            self.failures.extend(result.failures);
        }
        Ok(())
    }

    pub fn verify_final(&mut self, label: &str) -> Outcome<Report> {
        self.settle()?;
        let fresh_volume = Volume::open(Arc::new(FileDevice::open(&self.image, Access::ReadOnly)?))?;
        let report = check(&fresh_volume)?;
        for finding in report.findings_absent_from(&self.baseline).iter().take(10) {
            self.failures.push(format!("{label}: final state: {:?} [{}] {}", finding.severity, finding.check, finding.message));
        }
        Ok(report)
    }

    fn describe(&self, writes: &[Unit]) -> String {
        let Some(ntfs::data::Stream::NonResident(mft)) = Some(self.volume.mft_stream()) else { return String::new() };
        let cluster = self.volume.cluster_size() as u64;
        let record = self.volume.record_size();
        writes
            .iter()
            .map(|(offset, data)| {
                let lcn = offset / cluster;
                let inside = mft.runs.iter().find(|r| r.lcn.is_some_and(|l| lcn >= l && lcn < l + r.length));
                match inside {
                    Some(run) => {
                        let byte = (run.vcn + lcn - run.lcn.unwrap()) * cluster + offset % cluster;
                        format!("records {}..{}", byte / record, (byte + data.len() as u64).div_ceil(record))
                    }
                    None => format!("lcn {lcn} (+{} bytes)", data.len()),
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub fn device_for_tests(&self) -> Arc<dyn BlockDevice> {
        self.device.clone()
    }

    pub fn new_findings(&self, report: &Report) -> Vec<ntfs::check::Finding> {
        report.findings_absent_from(&self.baseline).into_iter().cloned().collect()
    }

    pub fn fail(&mut self, message: String) {
        let message = self.redacted(message);
        self.failures.push(message);
    }

    pub fn redact(&mut self, secret: &str, replacement: String) {
        self.redactions.push((secret.to_string(), replacement));
        self.redactions.sort_by_key(|(secret, _)| std::cmp::Reverse(secret.len()));
    }

    pub fn redacted(&self, mut message: String) -> String {
        for (secret, replacement) in &self.redactions {
            message = message.replace(secret.as_str(), replacement);
        }
        message
    }
}

type Unit = (u64, Vec<u8>);

struct CrashState {
    at: String,
    completed: usize,
    torn: Vec<usize>,
}

impl CrashState {
    fn writes(&self, units: &[Vec<Unit>]) -> Vec<Unit> {
        let durable = units[..self.completed].iter().flatten().cloned();
        durable.chain(self.torn.iter().map(|&i| units[self.completed][i].clone())).collect()
    }
}

#[derive(Default)]
struct Examined {
    failures: Vec<String>,
    checked: bool,
    errored: bool,
    leaked: bool,
    repaired: bool,
}

fn examine(device: &Arc<FileDevice>, baseline: &Report, units: &[Vec<Unit>], state: &CrashState, invariant: &(dyn Fn(&Volume) -> ntfs::Result<bool> + Sync)) -> Examined {
    let mut result = Examined::default();
    let at = &state.at;
    let overlay = Arc::new(OverlayDevice::new(device.clone() as Arc<dyn BlockDevice>));
    for (offset, data) in state.writes(units) {
        if let Err(e) = overlay.write_blocks(offset, &data) {
            result.failures.push(format!("{at}: overlay write failed: {e}"));
            return result;
        }
    }
    let (volume, report) = match Volume::open(overlay).and_then(|v| Ok((check(&v)?, invariant(&v), v))) {
        Ok((report, holds, volume)) => {
            if !matches!(holds, Ok(true)) {
                result.failures.push(format!("{at}: invariant broken ({holds:?})"));
            }
            (volume, report)
        }
        Err(e) => {
            result.failures.push(format!("{at}: volume unreadable: {e}"));
            return result;
        }
    };
    result.checked = true;
    let fresh = report.findings_absent_from(baseline);
    if fresh.iter().any(|f| f.severity == Severity::Error) {
        result.errored = true;
        for finding in fresh.iter().filter(|f| f.severity == Severity::Error).take(5) {
            result.failures.push(format!("{at}: [{}] {}", finding.check, finding.message));
        }
        return result;
    }
    if fresh.is_empty() {
        return result;
    }
    result.leaked = true;
    let repaired = match volume.repair(fresh.iter().copied()) {
        Ok(r) => r,
        Err(e) => {
            result.failures.push(format!("{at}: repair failed: {e}"));
            return result;
        }
    };
    for reason in repaired.skipped {
        result.failures.push(format!("{at}: repair skipped: {reason}"));
    }
    match check(&volume) {
        Ok(after) => {
            let left = after.findings_absent_from(baseline);
            for finding in left.iter().take(5) {
                result.failures.push(format!("{at}: after repair: {:?} [{}] {}", finding.severity, finding.check, finding.message));
            }
            result.repaired = left.is_empty();
        }
        Err(e) => result.failures.push(format!("{at}: unreadable after repair: {e}")),
    }
    result
}

fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::env::var("MNTR_JOBS").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get())).max(1);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut results: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    let slots = std::sync::Mutex::new(&mut results);
    std::thread::scope(|scope| {
        for _ in 0..workers.min(items.len()) {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(item) = items.get(index) else { break };
                    let value = work(item);
                    slots.lock().unwrap()[index] = Some(value);
                }
            });
        }
    });
    results.into_iter().map(|r| r.expect("every crash state examined")).collect()
}

const ATOMIC_UNIT: u64 = 4096;
const SAMPLED_UNITS: usize = 12;

fn units(phase: &Phase) -> impl Iterator<Item = Unit> + '_ {
    phase.writes.iter().flat_map(|(offset, data)| {
        let mut pieces = Vec::new();
        let mut at = *offset;
        let end = offset + data.len() as u64;
        while at < end {
            let next = ((at / ATOMIC_UNIT) + 1) * ATOMIC_UNIT;
            let stop = next.min(end);
            pieces.push((at, data[(at - offset) as usize..(stop - offset) as usize].to_vec()));
            at = stop;
        }
        pieces
    })
}

fn next_random(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn torn_subsets(units: usize, seed: &mut u64) -> Vec<(String, Vec<usize>)> {
    if units < 2 {
        return Vec::new();
    }
    let mut picks: Vec<usize> = (0..units).collect();
    while picks.len() > SAMPLED_UNITS {
        let drop = (next_random(seed) % picks.len() as u64) as usize;
        picks.remove(drop);
    }
    let mut subsets = Vec::new();
    for &i in &picks {
        subsets.push((format!("only unit {i}"), vec![i]));
        if units > 2 {
            subsets.push((format!("all but unit {i}"), (0..units).filter(|&j| j != i).collect()));
        }
    }
    for round in 0..2 {
        let mask = next_random(seed);
        let chosen: Vec<usize> = (0..units).filter(|j| mask >> (j % 64) & 1 == 1).collect();
        if !chosen.is_empty() && chosen.len() < units {
            subsets.push((format!("random subset {round}"), chosen));
        }
    }
    subsets
}

pub fn run(fixture: PathBuf, workload: &str, argument: Option<&str>) -> Outcome<bool> {
    let started = Instant::now();
    let mut harness = Harness::new(&fixture, workload)?;
    println!("fixture                 {}", fixture.display());
    println!("baseline findings       {} ({} errors)", harness.baseline.findings.len(), harness.baseline.errors());
    let expectation = workloads::run(&mut harness, workload, argument).map_err(|e| harness.redacted(e.to_string()))?;
    let report = harness.verify_final(workload).map_err(|e| harness.redacted(e.to_string()))?;
    println!("final check             {}", if report.is_clean() { "CLEAN" } else { "ERRORS" });
    println!("syncs                   {} ({} levels, batch size {})", harness.syncs, harness.levels_written, harness.batch_size);
    println!("free-space checks       {}", harness.space_checks);
    println!("retries after freeing   {}", harness.space_retries);
    println!("crash states checked    {}", harness.crash_checks);
    println!("crash states with leaks {}", harness.crash_states_with_leaks);
    println!("  repaired to baseline  {}", harness.crash_states_repaired);
    oracle::verify(&mut harness, &expectation).map_err(|e| harness.redacted(e.to_string()))?;
    println!("failures                {}", harness.failures.len());
    for failure in harness.failures.iter().take(30) {
        println!("  {failure}");
    }
    println!("time                    {:.1}s", started.elapsed().as_secs_f64());
    if harness.failures.is_empty() {
        let _ = std::fs::remove_file(&harness.image);
    }
    Ok(harness.failures.is_empty())
}
