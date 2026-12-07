use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::access::{self, Access};
use crate::arbitration::{Sighting, Verdict, Watcher};
use crate::config::{Backend, Config};
use crate::disks::{self, Driver};
use crate::exports::{self, Exports};
use crate::health;
use crate::logs::{KEPT_FILES, LIMIT_BYTES, Log};
use crate::mounting;
use crate::notify;
use crate::owner;
use crate::policy::{self, Plan};
use crate::power::Sleeper;
use crate::snapshot::{self, Entry, State};
use crate::writes::Writes;

const SLEEP_DEADLINE: Duration = Duration::from_secs(20);
const SETTLE_AFTER_REFUSAL: Duration = Duration::from_millis(1500);
const EXPORT_WATCH: Duration = Duration::from_secs(2);
const ABSENCE_BEFORE_RELEASE: Duration = Duration::from_secs(4);
const ACCESS_WATCH: Duration = Duration::from_secs(2);
const ACCESS_MARKER: &str = "waiting-for-full-disk-access";

pub type Reply = Sender<Result<String, String>>;

pub enum Job {
    Take { id: String, reply: Option<Reply>, bounce: bool },
    TakeAll { reply: Option<Reply>, bounce: bool },
    Sleep { done: Sender<()> },
    Wake { done: Option<Sender<()>> },
    Released { id: String, trigger: &'static str },
    Resume,
    Remount { id: String },
    Eject { id: String, reply: Reply },
    Shutdown { done: Sender<()> },
}

struct Volume {
    label: String,
    state: State,
    mount_point: Option<PathBuf>,
    reason: String,
}

pub struct Daemon {
    pub config: Config,
    pub log: Log,
    volumes: Mutex<BTreeMap<String, Volume>>,
    apple_may_mount: Mutex<BTreeSet<String>>,
    pending: Mutex<BTreeSet<String>>,
    refused_at: Mutex<BTreeMap<String, Instant>>,
    mounting: Mutex<BTreeSet<String>>,
    flushable: Mutex<BTreeSet<String>>,
    remounts_waiting: Mutex<BTreeSet<String>>,
    exports: Exports,
    jobs: Mutex<Sender<Job>>,
    access: Mutex<Access>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl Daemon {
    pub fn start(config: Config) -> &'static Daemon {
        let (sender, receiver) = mpsc::channel();
        let log = Log::new(&config.log_path, LIMIT_BYTES, KEPT_FILES);
        let exports = Exports::new(config.exports_path(), config.durability);
        let daemon: &'static Daemon = Box::leak(Box::new(Daemon {
            config,
            log,
            volumes: Mutex::new(BTreeMap::new()),
            apple_may_mount: Mutex::new(BTreeSet::new()),
            pending: Mutex::new(BTreeSet::new()),
            refused_at: Mutex::new(BTreeMap::new()),
            mounting: Mutex::new(BTreeSet::new()),
            flushable: Mutex::new(BTreeSet::new()),
            remounts_waiting: Mutex::new(BTreeSet::new()),
            exports,
            jobs: Mutex::new(sender),
            access: Mutex::new(access::of_this_process()),
        }));
        std::thread::spawn(move || daemon.work(receiver));
        std::thread::spawn(move || daemon.watch_exports());
        daemon
    }

    pub fn access(&self) -> Access {
        *locked(&self.access)
    }

    pub fn first_jobs(&'static self) {
        let marker = self.config.state_dir.join(ACCESS_MARKER);
        let access = self.access();
        self.log.write(&format!("Full Disk Access: {}", access.word()));
        self.submit(Job::Resume);
        if access == Access::Missing {
            let _ = std::fs::write(&marker, "");
            self.log.write(&format!("mntr-daemon cannot open drives until it has Full Disk Access: {}", access::HOW_TO_GRANT));
            std::thread::spawn(move || self.wait_for_access());
        }
        let granted_since_last_run = access == Access::Granted && std::fs::remove_file(&marker).is_ok();
        if granted_since_last_run {
            self.log.write("Full Disk Access was granted; taking over NTFS drives macOS mounted meanwhile");
        }
        self.submit(Job::TakeAll { reply: None, bounce: granted_since_last_run });
    }

    fn wait_for_access(&'static self) {
        loop {
            std::thread::sleep(ACCESS_WATCH);
            if access::of_a_fresh_process() != Access::Granted {
                continue;
            }
            if access::of_this_process() == Access::Granted {
                *locked(&self.access) = Access::Granted;
                let _ = std::fs::remove_file(self.config.state_dir.join(ACCESS_MARKER));
                self.log.write("Full Disk Access was granted; taking over NTFS drives");
                self.submit(Job::TakeAll { reply: None, bounce: true });
            } else {
                self.log.write("Full Disk Access was granted; restarting mntr-daemon so it applies");
                let (done, finished) = mpsc::channel();
                self.submit(Job::Shutdown { done });
                let _ = finished.recv_timeout(Duration::from_secs(60));
                std::process::exit(0);
            }
            return;
        }
    }

    fn tell(&self, label: &str, message: &str) {
        if self.config.desktop {
            notify::tell(&format!("mntr: {label}"), message);
        }
    }

    pub fn submit(&self, job: Job) {
        let _ = locked(&self.jobs).send(job);
    }

    pub fn ask(&self, job: impl FnOnce(Reply) -> Job, deadline: Duration) -> Result<String, String> {
        let (reply, answer) = mpsc::channel();
        self.submit(job(reply));
        answer.recv_timeout(deadline).map_err(|_| "mntr-daemon did not finish in time".to_string())?
    }

    fn work(&self, jobs: Receiver<Job>) {
        for job in jobs {
            let survived = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(job)));
            if survived.is_err() {
                self.log.write("a mntr-daemon job panicked; the daemon keeps running (details above)");
            }
            self.publish();
        }
    }

    fn run(&self, job: Job) {
        {
            match job {
                Job::Take { id, reply, bounce } => {
                    let outcome = self.take(&id, bounce);
                    locked(&self.pending).remove(&id);
                    if let Some(reply) = reply {
                        let _ = reply.send(outcome);
                    }
                }
                Job::TakeAll { reply, bounce } => {
                    let outcome = self.take_all(bounce);
                    if let Some(reply) = reply {
                        let _ = reply.send(outcome);
                    }
                }
                Job::Sleep { done } => {
                    self.sleep();
                    let _ = done.send(());
                }
                Job::Wake { done } => {
                    self.wake();
                    if let Some(done) = done {
                        let _ = done.send(());
                    }
                }
                Job::Released { id, trigger } => self.release(&id, trigger),
                Job::Resume => self.resume(),
                Job::Remount { id } => self.remount_with_current_options(&id),
                Job::Eject { id, reply } => {
                    let _ = reply.send(self.eject(&id));
                }
                Job::Shutdown { done } => {
                    self.shut_down();
                    let _ = done.send(());
                }
            }
        }
    }

    fn take_all(&self, bounce: bool) -> Result<String, String> {
        let mut said = Vec::new();
        for disk in disks::claimed(&self.config)? {
            if !self.config.wants_source(disk.is_disk_image()) {
                continue;
            }
            let outcome = match disk.driver {
                Driver::Mntr { writable } => Ok(self.adopt(&disk.id, &disk.label, writable, disk.mount_point.map(PathBuf::from))),
                Driver::Apple { .. } | Driver::Unmounted => self.take(&disk.id, bounce),
            };
            said.push(outcome.unwrap_or_else(|e| e));
        }
        Ok(match said.is_empty() {
            true => "no NTFS volumes attached".into(),
            false => said.join("\n"),
        })
    }

    fn adopt(&self, id: &str, label: &str, writable: bool, mount_point: Option<PathBuf>) -> String {
        let previous = snapshot::read(&self.config.snapshot_path()).unwrap_or_default();
        let reason = previous.into_iter().find(|e| e.id == id).map(|e| e.reason).unwrap_or_default();
        let state = if writable { State::ReadWrite } else { State::ReadOnly };
        locked(&self.flushable).insert(id.to_string());
        self.record(id, label, state.clone(), mount_point, reason);
        let message = format!("{id} ({label}) is already mounted {} by mntr", state.word());
        self.log.write(&message);
        message
    }

    pub fn writes(&self) -> Writes {
        Writes::of(self.exports.durability())
    }

    pub fn set_writes(&self, writes: Writes) -> Result<String, String> {
        writes.save(&self.config.settings_dir).map_err(|e| format!("could not save the setting in {}: {e}", self.config.settings_dir.display()))?;
        self.exports.set_durability(writes.durability());
        self.log.write(&format!("write mode set to {}", writes.word()));
        if writes == Writes::Strict {
            for problem in self.exports.sync_all() {
                self.log.write(&problem);
            }
        }
        Ok(writes.describe())
    }

    pub fn flush(&self, id: &str) -> Result<String, String> {
        if !locked(&self.flushable).contains(id) && !locked(&self.mounting).contains(id) {
            return Err(format!("{id} is not mounted by mntr"));
        }
        crate::flush::synchronize(id).map(|took| format!("{}us", took.as_micros())).map_err(|e| format!("flush {id}: {e}"))
    }

    fn settle(&self, id: &str) {
        loop {
            let Some(refused) = locked(&self.refused_at).get(id).copied() else {
                return;
            };
            let quiet = refused.elapsed();
            if quiet >= SETTLE_AFTER_REFUSAL {
                locked(&self.refused_at).remove(id);
                return;
            }
            std::thread::sleep(SETTLE_AFTER_REFUSAL - quiet);
        }
    }

    fn take(&self, id: &str, bounce: bool) -> Result<String, String> {
        self.settle(id);
        if self.exports.is_live(id) {
            let label = locked(&self.volumes).get(id).map(|v| v.label.clone()).unwrap_or_default();
            return Ok(format!("{id} ({label}) is already mounted by mntr"));
        }
        let device = format!("/dev/{id}");
        let facts = disks::facts_of(id)?;
        let label = facts.label;
        let current = disks::mounted_at(&device);
        let ours = current.as_ref().is_some_and(|m| m.kind == self.config.module);
        if !ours && !self.config.claims(&facts.kind, facts.is_disk_image) {
            return Err(format!("{id} ({label}) is a {} volume, which mntr does not handle", if facts.kind.is_empty() { "non-file-system" } else { &facts.kind }));
        }
        let opened_from_a_terminal = facts.is_disk_image && self.config.images_only && !access::pretending();
        let blocked = self.access() == Access::Missing && !opened_from_a_terminal;
        let no_access = || format!("mntr-daemon does not have Full Disk Access yet; {}", access::HOW_TO_GRANT);
        if let Some(current) = current {
            if current.kind == self.config.module {
                return Ok(self.adopt(id, &label, !current.read_only(), Some(PathBuf::from(current.path))));
            }
            if blocked {
                let message = format!("{id} ({label}) stays with the macOS {} driver: {}", current.kind, no_access());
                self.log.write(&message);
                self.record(id, &label, State::Macos, Some(PathBuf::from(current.path)), no_access());
                return Err(message);
            }
            if !bounce {
                let message = format!("{id} ({label}) was already mounted by the macOS {} driver; run `mntr mount {id}` to remount it with mntr", current.kind);
                self.log.write(&message);
                self.record(id, &label, State::Macos, Some(PathBuf::from(current.path)), message.clone());
                return Ok(message);
            }
            locked(&self.volumes).remove(id);
            if let Err(problem) = mounting::unmount(id) {
                let message = format!("{id} ({label}) stays with macOS {}: it could not be unmounted ({problem})", current.kind);
                self.log.write(&message);
                self.record(id, &label, State::Macos, Some(PathBuf::from(current.path)), message.clone());
                return Err(message);
            }
            self.log.write(&format!("{id} ({label}) unmounted from macOS {} to remount with mntr", current.kind));
        }
        if blocked {
            return self.hand_to_apple(id, &label, no_access());
        }
        let plan = match self.config.probe_health {
            true => match health::probe(&device) {
                Ok(health) => policy::plan(Ok(&health)),
                Err(problem) => policy::plan(Err(&problem)),
            },
            false => Plan::ReadWrite,
        };
        match plan {
            Plan::ReadWrite => self.mount(id, &label, None),
            Plan::ReadOnly(reason) => self.mount(id, &label, Some(reason)),
            Plan::LeaveToApple(reason) => self.hand_to_apple(id, &label, reason),
        }
    }

    fn mount(&self, id: &str, label: &str, read_only_because: Option<String>) -> Result<String, String> {
        if self.config.backend == Backend::Nfs {
            return self.export(id, label, read_only_because);
        }
        locked(&self.mounting).insert(id.to_string());
        let mounted = mounting::mount_with_module(&self.config, id, label, read_only_because.is_some());
        if mounted.is_ok() {
            locked(&self.flushable).insert(id.to_string());
        }
        locked(&self.mounting).remove(id);
        match mounted {
            Ok(point) => {
                let state = if read_only_because.is_some() { State::ReadOnly } else { State::ReadWrite };
                let reason = read_only_because.unwrap_or_default();
                let because = if reason.is_empty() { String::new() } else { format!(" because {reason}") };
                let message = format!("{id} ({label}) mounted {} at {}{because}", state.word(), point.display());
                self.log.write(&message);
                self.record(id, label, state, Some(point), reason);
                Ok(message)
            }
            Err(problem) => {
                let planned = read_only_because.map(|r| format!("; it would have been read-only because {r}")).unwrap_or_default();
                self.hand_to_apple(id, label, format!("the mntr file system could not mount it ({problem}){planned}"))
            }
        }
    }

    fn note_hook(&self, id: &str) -> crate::exports::Note {
        let (path, id) = (self.config.log_path.clone(), id.to_string());
        Box::new(move |line| Log::new(path, LIMIT_BYTES, KEPT_FILES).write(&format!("{id} {line}")))
    }

    fn released_hook(&self, id: &str) -> impl Fn() + Send + Sync + 'static {
        let jobs = Mutex::new(locked(&self.jobs).clone());
        let id = id.to_string();
        move || {
            let _ = locked(&jobs).send(Job::Released { id: id.clone(), trigger: "the NFS client sent an unmount call" });
        }
    }

    fn export(&self, id: &str, label: &str, read_only_because: Option<String>) -> Result<String, String> {
        let point = mounting::unused_mount_point(&self.config.volumes_root, label);
        match self.exports.start(id, point, read_only_because.clone(), owner::console_user(), self.released_hook(id), self.note_hook(id)) {
            Ok(exported) => {
                let state = if exported.writable { State::ReadWrite } else { State::ReadOnly };
                let reason = exported.read_only_because.unwrap_or_default();
                let because = if reason.is_empty() { String::new() } else { format!(" because {reason}") };
                let repaired = if exported.repaired > 0 { format!(" after repairing {} leftovers of an interrupted session", exported.repaired) } else { String::new() };
                let message = format!("{id} ({label}) mounted {} at {}{because}{repaired}", state.word(), exported.mount_point.display());
                self.log.write(&message);
                if !reason.is_empty() {
                    self.tell(label, &format!("{label} is read-only: {reason}."));
                }
                self.record(id, label, state, Some(exported.mount_point), reason);
                Ok(message)
            }
            Err(problem) => {
                let planned = read_only_because.map(|r| format!("; it would have been read-only because {r}")).unwrap_or_default();
                self.hand_to_apple(id, label, format!("mntr could not mount it ({problem}){planned}"))
            }
        }
    }

    fn released(&self, id: &str) -> bool {
        !self.exports.still_mounted(id) && !self.exports.client_connected(id)
    }

    fn release(&self, id: &str, trigger: &str) {
        if !self.exports.is_live(id) || !self.released(id) {
            return;
        }
        let label = locked(&self.volumes).get(id).map(|v| v.label.clone()).unwrap_or_default();
        self.log.write(&format!("{id} ({label}) looks unmounted ({trigger}); evidence: {}", self.exports.mount_evidence(id)));
        match self.exports.stop(id, false) {
            Ok(()) => self.log.write(&format!("{id} ({label}) was ejected; the volume was closed cleanly")),
            Err(problem) => self.log.write(&format!("{id} ({label}) was ejected but closing it failed: {problem}")),
        }
        if let Some(volume) = locked(&self.volumes).get_mut(id) {
            if volume.state != State::Asleep {
                volume.state = State::Unmounted;
                volume.reason.clear();
            }
            volume.mount_point = None;
        }
    }

    pub fn dot_clean(&self, path: &std::path::Path, recursive: bool) -> Result<String, String> {
        let record = self
            .exports
            .records()
            .into_iter()
            .filter(|r| path.starts_with(&r.mount_point))
            .max_by_key(|r| r.mount_point.components().count())
            .ok_or_else(|| format!("{} is not on a volume mounted by mntr", path.display()))?;
        let borrowed = self.exports.borrow(&record.id).ok_or("the volume was just unmounted")?;
        let fs = borrowed.filesystem();
        let mut folder = fs.root().map_err(|e| e.to_string())?;
        let relative = path.strip_prefix(&record.mount_point).map_err(|e| e.to_string())?;
        for component in relative.components() {
            let name = crate::corefoundation::nfc(&component.as_os_str().to_string_lossy());
            folder = fs.lookup(folder, &name).map_err(|e| format!("cannot find {name:?} inside {}: {e}", record.mount_point.display()))?.id;
        }
        let mut report = mntr_nfs::dotclean::Report::default();
        let outcome = mntr_nfs::dotclean::clean(fs, folder, recursive, &|| borrowed.stopping(), &mut report);
        for &(merged_file, sibling) in &report.merged_into {
            borrowed.context().sidecars.alias(merged_file, sibling);
        }
        let synced = fs.sync();
        outcome.map_err(|e| format!("dot-clean stopped: {e} (so far: {report})"))?;
        synced.map_err(|e| format!("dot-clean could not save its changes: {e}"))?;
        self.log.write(&format!("{} dot-clean{}: {report}", record.id, if recursive { " (recursive)" } else { "" }));
        Ok(report.to_string())
    }

    fn eject(&self, id: &str) -> Result<String, String> {
        let label = locked(&self.volumes).get(id).map(|v| v.label.clone()).unwrap_or_default();
        if self.exports.is_live(id) {
            self.exports.stop(id, false).map_err(|problem| format!("{id} ({label}) could not be ejected: {problem}"))?;
            self.log.write(&format!("{id} ({label}) unmounted and closed cleanly for eject"));
        }
        locked(&self.volumes).remove(id);
        mounting::eject(id).map_err(|problem| format!("{id} ({label}) was closed but the disk could not be ejected: {problem}"))?;
        Ok(format!("{label} ({id}) ejected; it is safe to unplug"))
    }

    fn shut_down(&self) {
        let records = self.exports.records();
        self.log.write(&format!("mntr-daemon is stopping; closing {} volume(s)", records.len()));
        for record in records {
            let id = record.id;
            let outcome = self.exports.stop(&id, false).or_else(|busy| self.exports.stop(&id, true).map_err(|forced| format!("{busy}; forced: {forced}")));
            match outcome {
                Ok(()) => self.log.write(&format!("{id} unmounted and closed cleanly because mntr-daemon is stopping")),
                Err(problem) => self.log.write(&format!("{id} could not be closed cleanly while stopping: {problem}")),
            }
        }
        self.log.write("mntr-daemon stopped");
    }

    fn resume(&self) {
        for record in exports::read_records(&self.config.exports_path()) {
            let (id, point, token) = (record.id.clone(), record.mount_point.clone(), record.token.clone());
            if !exports::nfs_mount_at(&point, &token) {
                continue;
            }
            let label = disks::facts_of(&id).map(|f| f.label).unwrap_or_default();
            let writable = record.writable;
            let current_options = record.mounted_with_current_options();
            match self.exports.resume(record, owner::console_user(), self.released_hook(&id), self.note_hook(&id)) {
                Ok(repaired) => {
                    let state = if writable { State::ReadWrite } else { State::ReadOnly };
                    self.log.write(&format!("{id} ({label}) resumed at {} after a daemon restart; {repaired} leftovers repaired", point.display()));
                    self.record(&id, &label, state, Some(point), String::new());
                    if !current_options {
                        self.log.write(&format!("{id} ({label}) was mounted by an earlier version of mntr; it will be mounted again with the current options once nothing is using it"));
                    }
                }
                Err(problem) => {
                    let _ = std::process::Command::new("/sbin/umount").arg("-f").arg(&point).output();
                    mounting::remove_mount_point(&point);
                    self.log.write(&format!("{id} ({label}) could not be resumed ({problem}); its stale mount at {} was removed", point.display()));
                }
            }
        }
    }

    fn outdated_mounts(&self) -> Vec<String> {
        let records = self.exports.records().into_iter();
        records.filter(|r| !r.mounted_with_current_options() && exports::nfs_mount_at(&r.mount_point, &r.token)).map(|r| r.id).collect()
    }

    fn remount_with_current_options(&self, id: &str) {
        if !self.outdated_mounts().iter().any(|outdated| outdated == id) {
            locked(&self.remounts_waiting).remove(id);
            return;
        }
        let label = locked(&self.volumes).get(id).map(|v| v.label.clone()).unwrap_or_default();
        match self.exports.stop(id, false) {
            Ok(()) => {
                locked(&self.remounts_waiting).remove(id);
                locked(&self.volumes).remove(id);
                self.log.write(&format!("{id} ({label}) unmounted from its earlier mount; mounting it again with the current options"));
                if let Err(problem) = self.take(id, false) {
                    self.log.write(&format!("{id} ({label}) could not be mounted again: {problem}"));
                    self.tell(&label, &format!("could not be mounted again after updating mntr: {problem}"));
                }
            }
            Err(busy) => {
                if locked(&self.remounts_waiting).insert(id.to_string()) {
                    self.log.write(&format!("{id} ({label}) is in use ({busy}); retrying the remount every {} s", EXPORT_WATCH.as_secs()));
                }
            }
        }
    }

    fn watch_exports(&self) {
        let mut missing_since: BTreeMap<String, Instant> = BTreeMap::new();
        let mut failing: BTreeMap<String, String> = BTreeMap::new();
        loop {
            std::thread::sleep(EXPORT_WATCH);
            self.report_flush_failures(&mut failing);
            for id in self.outdated_mounts() {
                self.submit(Job::Remount { id });
            }
            let records = self.exports.records();
            missing_since.retain(|id, _| records.iter().any(|r| &r.id == id));
            for record in records {
                let id = record.id;
                if !self.released(&id) {
                    if missing_since.remove(&id).is_some() {
                        self.log.write(&format!("{id} is mounted again or its client is still connected; keeping it exported ({})", self.exports.mount_evidence(&id)));
                    }
                    continue;
                }
                let first_miss = *missing_since.entry(id.clone()).or_insert_with(|| {
                    self.log.write(&format!("{id} looks unmounted; confirming ({})", self.exports.mount_evidence(&id)));
                    Instant::now()
                });
                if first_miss.elapsed() >= ABSENCE_BEFORE_RELEASE {
                    missing_since.remove(&id);
                    self.submit(Job::Released { id, trigger: "unmounted and disconnected for 4 s" });
                }
            }
        }
    }

    fn report_flush_failures(&self, failing: &mut BTreeMap<String, String>) {
        let now = self.exports.flush_failures();
        failing.retain(|id, _| now.iter().any(|(live, _)| live == id));
        for (id, failure) in now {
            match (failure, failing.contains_key(&id)) {
                (Some(problem), _) if failing.get(&id) != Some(&problem) => {
                    self.log.write(&format!("{id} background write to the disk failed: {problem}; writes to this volume are refused until a flush succeeds"));
                    self.tell(&id, &format!("Writing to the disk failed: {problem}. New writes are refused; eject the drive and check it."));
                    failing.insert(id, problem);
                }
                (None, true) => {
                    self.log.write(&format!("{id} background writes to the disk succeed again"));
                    failing.remove(&id);
                }
                _ => {}
            }
        }
    }

    fn hand_to_apple(&self, id: &str, label: &str, reason: String) -> Result<String, String> {
        locked(&self.apple_may_mount).insert(id.to_string());
        let outcome = mounting::mount_with_apple(id);
        locked(&self.apple_may_mount).remove(id);
        match outcome {
            Ok(()) => {
                let point = disks::mounted_at(&format!("/dev/{id}")).map(|m| PathBuf::from(m.path));
                let message = format!("{id} ({label}) left to the macOS driver: {reason}");
                self.log.write(&message);
                self.tell(label, &format!("{label} is read-only (macOS driver): {reason}."));
                self.record(id, label, State::Macos, point, reason);
                Err(message)
            }
            Err(problem) => {
                let message = format!("{id} ({label}) is not mounted: {reason}; macOS refused too ({problem})");
                self.log.write(&message);
                self.tell(label, &format!("{label} could not be mounted: {reason}."));
                self.record(id, label, State::Unmounted, None, message.clone());
                Err(message)
            }
        }
    }

    fn sleep(&self) {
        mounting::flush_everything();
        let ours: Vec<String> = locked(&self.volumes).iter().filter(|(_, v)| matches!(v.state, State::ReadWrite | State::ReadOnly)).map(|(id, _)| id.clone()).collect();
        for id in ours {
            let awake = self.set_state(&id, State::Asleep);
            if self.exports.is_live(&id) {
                match self.exports.stop(&id, false) {
                    Ok(()) => self.log.write(&format!("{id} unmounted cleanly for sleep")),
                    Err(problem) => {
                        if let Some(state) = awake {
                            self.set_state(&id, state);
                        }
                        let flushed = self.exports.sync(&id).map_or_else(|e| format!("flushing failed too: {e}"), |_| "its data flushed".into());
                        self.log.write(&format!("{id} stays mounted through sleep, {flushed}: {problem}"));
                    }
                }
                continue;
            }
            match mounting::unmount(&id) {
                Ok(()) => {
                    if let Some(point) = locked(&self.volumes).get_mut(&id).and_then(|v| v.mount_point.take()) {
                        mounting::remove_mount_point(&point);
                    }
                    self.log.write(&format!("{id} unmounted cleanly for sleep"));
                }
                Err(problem) => {
                    if let Some(state) = awake {
                        self.set_state(&id, state);
                    }
                    self.log.write(&format!("{id} stays mounted through sleep, its data flushed: {problem}"));
                }
            }
        }
    }

    fn wake(&self) {
        let asleep: Vec<String> = locked(&self.volumes).iter().filter(|(_, v)| v.state == State::Asleep).map(|(id, _)| id.clone()).collect();
        for id in asleep {
            if disks::facts_of(&id).is_err() {
                locked(&self.volumes).remove(&id);
                self.log.write(&format!("{id} was removed during sleep"));
                continue;
            }
            let _ = self.take(&id, false);
        }
    }

    fn set_state(&self, id: &str, state: State) -> Option<State> {
        locked(&self.volumes).get_mut(id).map(|v| std::mem::replace(&mut v.state, state))
    }

    fn record(&self, id: &str, label: &str, state: State, mount_point: Option<PathBuf>, reason: String) {
        locked(&self.volumes).insert(id.to_string(), Volume { label: label.to_string(), state, mount_point, reason });
    }

    fn forget(&self, id: &str, gone: bool) {
        if !gone && (self.exports.is_live(id) || disks::mounted_at(&format!("/dev/{id}")).is_some()) {
            return;
        }
        if gone
            && self.exports.is_live(id)
            && let Err(problem) = self.exports.stop(id, true)
        {
            self.log.write(&format!("{id} vanished while mounted; it was force-unmounted and will be repaired on its next mount ({problem})"));
        }
        locked(&self.flushable).remove(id);
        let mut volumes = locked(&self.volumes);
        let Some(volume) = volumes.get_mut(id) else {
            return;
        };
        if volume.state == State::Asleep && !gone {
            return;
        }
        if let Some(point) = volume.mount_point.take() {
            mounting::remove_mount_point(&point);
        }
        let label = volume.label.clone();
        if gone {
            volumes.remove(id);
            self.log.write(&format!("{id} ({label}) disappeared"));
        } else {
            volume.state = State::Unmounted;
            volume.reason.clear();
            self.log.write(&format!("{id} ({label}) unmounted"));
        }
        drop(volumes);
        self.publish();
    }

    pub fn publish(&self) {
        let entries: Vec<Entry> = locked(&self.volumes)
            .iter()
            .map(|(id, v)| Entry {
                id: id.clone(),
                label: v.label.clone(),
                state: v.state.clone(),
                mount_point: v.mount_point.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
                reason: v.reason.clone(),
            })
            .collect();
        if let Err(e) = snapshot::write(&self.config.snapshot_path(), &entries) {
            self.log.write(&format!("could not write {}: {e}", self.config.snapshot_path().display()));
        }
    }
}

impl Watcher for Daemon {
    fn mount_requested(&self, disk: &Sighting) -> Verdict {
        if !self.config.claims(&disk.kind, disk.is_disk_image()) || locked(&self.apple_may_mount).contains(&disk.id) {
            return Verdict::Allow;
        }
        locked(&self.refused_at).insert(disk.id.clone(), Instant::now());
        if locked(&self.pending).insert(disk.id.clone()) {
            self.log.write(&format!("{} ({}): refused the macOS {} mount so mntr can mount it", disk.id, disk.label, disk.kind));
            self.submit(Job::Take { id: disk.id.clone(), reply: None, bounce: false });
        }
        Verdict::Refuse("mntr mounts this volume".into())
    }

    fn unmounted(&self, disk: &Sighting) {
        self.forget(&disk.id, false);
    }

    fn disappeared(&self, disk: &Sighting) {
        self.forget(&disk.id, true);
    }
}

impl Sleeper for Daemon {
    fn will_sleep(&self) {
        let (done, finished) = mpsc::channel();
        self.submit(Job::Sleep { done });
        if finished.recv_timeout(SLEEP_DEADLINE).is_err() {
            self.log.write("sleep preparation ran past its deadline; letting the system sleep");
        }
    }

    fn woke(&self) {
        self.submit(Job::Wake { done: None });
    }
}
