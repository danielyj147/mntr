use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::net::TcpListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use mntr_fs::{Durability, Filesystem, Mode};
use mntr_nfs::nfs3::{Context, Secret};
use mntr_nfs::rpc::Credentials;
use mntr_nfs::server::Server;
use ntfs::disk::{Access, FileDevice};

use crate::disks;
use crate::mounting;

const NFS_OPTIONS: &str = "vers=3,tcp,locallocks,nfc,nordirplus,rsize=262144,wsize=524288,readahead=5,dsize=65536";

type Serving = (Arc<Server>, JoinHandle<io::Result<()>>, u16);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: String,
    pub serial: u64,
    pub port: u16,
    pub secret: u64,
    pub token: String,
    pub mount_point: PathBuf,
    pub writable: bool,
    pub options: String,
}

impl Record {
    fn line(&self) -> String {
        format!("{}\t{:016x}\t{}\t{:016x}\t{}\t{}\t{}\t{}\n", self.id, self.serial, self.port, self.secret, self.token, self.mount_point.display(), self.writable, self.options)
    }

    pub fn mounted_with_current_options(&self) -> bool {
        self.options == NFS_OPTIONS
    }

    fn parse(line: &str) -> Option<Self> {
        let fields: Vec<&str> = line.split('\t').collect();
        let (fields, options) = match fields.as_slice() {
            [first @ .., options] if first.len() == 7 => (first, options.to_string()),
            all => (all, String::new()),
        };
        let [id, serial, port, secret, token, mount_point, writable] = fields else { return None };
        Some(Self {
            id: id.to_string(),
            serial: u64::from_str_radix(serial, 16).ok()?,
            port: port.parse().ok()?,
            secret: u64::from_str_radix(secret, 16).ok()?,
            token: token.to_string(),
            mount_point: PathBuf::from(mount_point),
            writable: *writable == "true",
            options,
        })
    }
}

pub struct Exported {
    pub mount_point: PathBuf,
    pub writable: bool,
    pub read_only_because: Option<String>,
    pub repaired: usize,
}

struct Live {
    record: Record,
    server: Arc<Server>,
    thread: JoinHandle<io::Result<()>>,
    stopping: Arc<AtomicBool>,
    warming: JoinHandle<()>,
}

pub type Note = Box<dyn FnOnce(String) + Send + 'static>;

pub struct Borrowed {
    server: Arc<Server>,
    stopping: Arc<AtomicBool>,
}

impl Borrowed {
    pub fn filesystem(&self) -> &Filesystem {
        &self.server.context().fs
    }

    pub fn context(&self) -> &mntr_nfs::nfs3::Context {
        self.server.context()
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }
}

pub struct Exports {
    path: PathBuf,
    durability: Mutex<Durability>,
    live: Mutex<BTreeMap<String, Live>>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn export_path(point: &Path) -> Result<String, String> {
    let Secret(value) = Secret::random().map_err(|e| format!("no randomness: {e}"))?;
    let name = point.file_name().map(|n| n.to_string_lossy().replace('/', ":")).unwrap_or_else(|| "Untitled".into());
    Ok(format!("/mntr-{value:016x}/{name}"))
}

pub fn read_records(path: &Path) -> Vec<Record> {
    fs::read_to_string(path).map(|text| text.lines().filter_map(Record::parse).collect()).unwrap_or_default()
}

pub fn nfs_mount_at(point: &Path, token: &str) -> bool {
    disks::mount_table().unwrap_or_default().iter().any(|m| m.kind == "nfs" && Path::new(&m.path) == point && m.device == format!("127.0.0.1:{token}"))
}

impl Exports {
    pub fn new(path: PathBuf, durability: Durability) -> Self {
        Self { path, durability: Mutex::new(durability), live: Mutex::new(BTreeMap::new()) }
    }

    pub fn durability(&self) -> Durability {
        *locked(&self.durability)
    }

    pub fn sync_all(&self) -> Vec<String> {
        let live: Vec<(String, Arc<Server>)> = locked(&self.live).iter().map(|(id, l)| (id.clone(), l.server.clone())).collect();
        live.into_iter().filter_map(|(id, server)| server.context().fs.sync().err().map(|e| format!("sync {id}: {e}"))).collect()
    }

    pub fn set_durability(&self, durability: Durability) {
        *locked(&self.durability) = durability;
        for live in locked(&self.live).values() {
            live.server.context().fs.set_durability(durability);
        }
    }

    pub fn flush_failures(&self) -> Vec<(String, Option<String>)> {
        locked(&self.live).iter().map(|(id, live)| (id.clone(), live.server.context().fs.flush_failure())).collect()
    }

    pub fn is_live(&self, id: &str) -> bool {
        locked(&self.live).contains_key(id)
    }

    pub fn records(&self) -> Vec<Record> {
        locked(&self.live).values().map(|l| l.record.clone()).collect()
    }

    fn persist(&self) {
        let text: String = locked(&self.live).values().map(|l| l.record.line()).collect();
        let staging = self.path.with_extension("new");
        if fs::write(&staging, text).is_ok() {
            let _ = fs::rename(&staging, &self.path);
        }
    }

    fn serve(&self, fs: Filesystem, owner: Credentials, secret: u64, port: u16) -> Result<Serving, String> {
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        fs.set_durability(self.durability());
        let server = Arc::new(Server::new(Context::new(fs, owner, Secret(secret))));
        let running = server.clone();
        let thread = thread::spawn(move || running.serve(listener));
        Ok((server, thread, port))
    }

    pub fn start(&self, id: &str, point: PathBuf, read_only_because: Option<String>, owner: Credentials, released: impl Fn() + Send + Sync + 'static, note: Note) -> Result<Exported, String> {
        let device = PathBuf::from(format!("/dev/r{id}"));
        let wants_writing = read_only_because.is_none();
        let access = if wants_writing { Access::WriteDevice } else { Access::ReadOnly };
        let opened = FileDevice::open(&device, access).map_err(|e| format!("cannot open {}: {e}", device.display()))?;
        let mode = if wants_writing { Mode::ReadWrite } else { Mode::ReadOnly };
        let (fs, report) = Filesystem::mount(Arc::new(opened), mode).map_err(|e| format!("the mntr engine refused it: {e}"))?;
        let writable = report.writable;
        let read_only_because = match (wants_writing, writable) {
            (true, false) => report.reason.clone().or(Some("the engine refused writing".into())),
            _ => read_only_because,
        };
        let serial = fs.serial();
        let Secret(secret) = Secret::random().map_err(|e| format!("no randomness: {e}"))?;
        let (server, thread, port) = self.serve(fs, owner, secret, 0)?;
        let token = export_path(&point)?;
        server.context().released.notify_with(released);
        server.context().admission.open(&token);
        let mounted = mount_nfs(port, &token, &point, writable, owner);
        server.context().admission.close();
        if let Err(problem) = mounted {
            let _ = shut_down(id, server, thread, None);
            return Err(problem);
        }
        let record = Record { id: id.to_string(), serial, port, secret, token, mount_point: point.clone(), writable, options: NFS_OPTIONS.to_string() };
        let warming = mntr_nfs::warming::start(&server, move |outcome| note(mntr_nfs::warming::describe(&outcome)));
        locked(&self.live).insert(id.to_string(), Live { record, server, thread, stopping: Arc::new(AtomicBool::new(false)), warming });
        self.persist();
        Ok(Exported { mount_point: point, writable, read_only_because, repaired: report.repaired })
    }

    pub fn resume(&self, record: Record, owner: Credentials, released: impl Fn() + Send + Sync + 'static, note: Note) -> Result<usize, String> {
        let device = PathBuf::from(format!("/dev/r{}", record.id));
        let access = if record.writable { Access::WriteDevice } else { Access::ReadOnly };
        let opened = FileDevice::open(&device, access).map_err(|e| format!("cannot open {}: {e}", device.display()))?;
        let mode = if record.writable { Mode::ReadWrite } else { Mode::ReadOnly };
        let (fs, report) = Filesystem::mount(Arc::new(opened), mode).map_err(|e| format!("the mntr engine refused it: {e}"))?;
        if fs.serial() != record.serial {
            return Err(format!("{} now holds a different volume", record.id));
        }
        let (server, thread, _) = self.serve(fs, owner, record.secret, record.port)?;
        server.context().released.notify_with(released);
        let warming = mntr_nfs::warming::start(&server, move |outcome| note(mntr_nfs::warming::describe(&outcome)));
        locked(&self.live).insert(record.id.clone(), Live { record, server, thread, stopping: Arc::new(AtomicBool::new(false)), warming });
        self.persist();
        Ok(report.repaired)
    }

    pub fn borrow(&self, id: &str) -> Option<Borrowed> {
        locked(&self.live).get(id).map(|l| Borrowed { server: l.server.clone(), stopping: l.stopping.clone() })
    }

    pub fn still_mounted(&self, id: &str) -> bool {
        locked(&self.live).get(id).is_some_and(|l| nfs_mount_at(&l.record.mount_point, &l.record.token))
    }

    pub fn client_connected(&self, id: &str) -> bool {
        locked(&self.live).get(id).is_some_and(|l| l.server.connected_clients() > 0)
    }

    pub fn mount_evidence(&self, id: &str) -> String {
        let Some(point) = locked(&self.live).get(id).map(|l| l.record.mount_point.clone()) else { return "not exported".into() };
        match disks::mount_table() {
            Ok(table) => {
                let at_point: Vec<String> = table
                    .iter()
                    .filter(|m| Path::new(&m.path) == point)
                    .map(|m| format!("{} from {}", m.kind, if m.device.starts_with("127.0.0.1:/mntr-") { "this export" } else { "elsewhere" }))
                    .collect();
                format!("{} mounts listed, at {}: [{}], client connections {}", table.len(), point.display(), at_point.join(", "), self.client_connected(id))
            }
            Err(e) => format!("mount table unreadable: {e}"),
        }
    }

    pub fn sync(&self, id: &str) -> Result<(), String> {
        let server = locked(&self.live).get(id).map(|l| l.server.clone()).ok_or_else(|| format!("{id} is not exported"))?;
        server.context().fs.sync().map_err(|e| format!("sync {id}: {e}"))
    }

    pub fn stop(&self, id: &str, force: bool) -> Result<(), String> {
        let Some((point, token)) = locked(&self.live).get(id).map(|l| {
            l.stopping.store(true, Ordering::SeqCst);
            (l.record.mount_point.clone(), l.record.token.clone())
        }) else {
            return Ok(());
        };
        if nfs_mount_at(&point, &token)
            && let Err(problem) = unmount_nfs(&point, force)
        {
            if let Some(live) = locked(&self.live).get(id) {
                live.stopping.store(false, Ordering::SeqCst);
            }
            return Err(problem);
        }
        let Some(live) = locked(&self.live).remove(id) else { return Ok(()) };
        self.persist();
        mounting::remove_mount_point(&point);
        shut_down(id, live.server, live.thread, Some(live.warming))
    }
}

fn shut_down(id: &str, server: Arc<Server>, thread: JoinHandle<io::Result<()>>, warming: Option<JoinHandle<()>>) -> Result<(), String> {
    server.stopper().store(true, Ordering::SeqCst);
    let _ = thread.join();
    if let Some(warming) = warming {
        let _ = warming.join();
    }
    for _ in 0..300 {
        if Arc::strong_count(&server) == 1 {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(100));
    }
    let server = Arc::try_unwrap(server).map_err(|_| format!("{id}: the server is still shared"))?;
    let context = server.into_context().ok_or_else(|| format!("{id}: requests still hold the volume"))?;
    let fs = Arc::try_unwrap(context.fs).map_err(|_| format!("{id}: the volume is still shared"))?;
    fs.unmount().map_err(|e| format!("{id}: closing the volume failed: {e}"))
}

fn mount_nfs(port: u16, token: &str, point: &Path, writable: bool, owner: Credentials) -> Result<(), String> {
    fs::create_dir_all(point).map_err(|e| format!("cannot create {}: {e}", point.display()))?;
    std::os::unix::fs::chown(point, Some(owner.uid), Some(owner.gid)).map_err(|e| format!("cannot hand {} to the console user: {e}", point.display()))?;
    let mut options = format!("{NFS_OPTIONS},port={port},mountport={port}");
    if !writable {
        options.push_str(",rdonly");
    }
    let output = Command::new("/sbin/mount_nfs").args(["-o", &options]).arg(format!("127.0.0.1:{token}")).arg(point).gid(owner.gid).uid(owner.uid).output().map_err(|e| format!("mount_nfs: {e}"))?;
    if output.status.success() && nfs_mount_at(point, token) {
        return Ok(());
    }
    mounting::remove_mount_point(point);
    let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if said.is_empty() { format!("mount_nfs exited with {}", output.status) } else { said })
}

fn unmount_nfs(point: &Path, force: bool) -> Result<(), String> {
    let mut command = Command::new("/sbin/umount");
    if force {
        command.arg("-f");
    }
    let output = command.arg(point).output().map_err(|e| format!("umount: {e}"))?;
    match output.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip_through_their_line_form() {
        let record = Record {
            id: "disk4s2".into(),
            serial: 0x1234_5678_9abc_def0,
            port: 52811,
            secret: 0x0fed_cba9_8765_4321,
            token: "/mntr-00112233aabbccdd".into(),
            mount_point: "/Volumes/Archive 1".into(),
            writable: true,
            options: NFS_OPTIONS.into(),
        };
        assert_eq!(Record::parse(record.line().trim_end()), Some(record.clone()));
        assert!(record.mounted_with_current_options());
    }

    #[test]
    fn records_from_before_mount_options_were_kept_are_marked_as_old() {
        let line = "disk4s2\t123456789abcdef0\t52811\t0fedcba987654321\t/mntr-00112233aabbccdd\t/Volumes/Archive 1\ttrue";
        let record = Record::parse(line).unwrap();
        assert_eq!(record.mount_point, PathBuf::from("/Volumes/Archive 1"));
        assert!(record.writable);
        assert!(!record.mounted_with_current_options());
    }
}
