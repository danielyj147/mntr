use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use mntr_fs::{Filesystem, Mode};
use mntr_nfs::nfs3::{Context, Secret};
use mntr_nfs::rpc::Credentials;
use mntr_nfs::server::Server;
use ntfs::disk::{Access, BlockDevice, FileDevice};

static SIGNALLED: AtomicBool = AtomicBool::new(false);
static FLUSHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const SIGINT: i32 = 2;
const SIGTERM: i32 = 15;

unsafe extern "C" {
    fn signal(signal: i32, handler: extern "C" fn(i32)) -> usize;
    fn getuid() -> u32;
    fn getgid() -> u32;
}

fn invoking_user() -> Credentials {
    let from_sudo = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u32>().ok());
    match (from_sudo("SUDO_UID"), from_sudo("SUDO_GID")) {
        (Some(uid), Some(gid)) => Credentials { uid, gid },
        _ => unsafe { Credentials { uid: getuid(), gid: getgid() } },
    }
}

extern "C" fn on_signal(_: i32) {
    SIGNALLED.store(true, Ordering::SeqCst);
}

const USAGE: &str = "usage: mntr-nfs serve <device-or-image> <port> [read-write]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (device, port, writable) = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["serve", device, port] => (PathBuf::from(device), port.to_string(), false),
        ["serve", device, port, "read-write"] => (PathBuf::from(device), port.to_string(), true),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match serve(&device, &port, writable) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mntr-nfs: {e}");
            ExitCode::FAILURE
        }
    }
}

fn serve(device: &Path, port: &str, writable: bool) -> Result<(), Box<dyn std::error::Error>> {
    let access = match (writable, device.starts_with("/dev")) {
        (false, _) => Access::ReadOnly,
        (true, true) => Access::WriteDevice,
        (true, false) => Access::WriteImage,
    };
    let mode = if writable { Mode::ReadWrite } else { Mode::ReadOnly };
    let opened: Arc<dyn BlockDevice> = Arc::new(FileDevice::open(device, access)?);
    let delay = std::env::var("MNTR_NFS_SLOW_DEVICE_MS").ok().and_then(|v| v.parse::<u64>().ok());
    let opened: Arc<dyn BlockDevice> = match delay {
        Some(millis) => Arc::new(SlowDevice { inner: opened, delay: Duration::from_millis(millis) }),
        None => opened,
    };
    let (fs, report) = Filesystem::mount(opened, mode)?;
    if writable && !report.writable {
        return Err(format!("volume refused read-write: {:?}", report.reason).into());
    }
    let listener = TcpListener::bind(("127.0.0.1", port.parse::<u16>()?))?;
    eprintln!("mntr-nfs serving {} {} on 127.0.0.1:{} (repaired {})", device.display(), if writable { "read-write" } else { "read-only" }, listener.local_addr()?.port(), report.repaired);
    unsafe {
        signal(SIGINT, on_signal);
        signal(SIGTERM, on_signal);
    }
    fs.set_durability(mntr_fs::Durability::from_environment());
    let context = Context::new(fs, invoking_user(), Secret::random()?);
    let export = std::env::var("MNTR_NFS_EXPORT").unwrap_or_else(|_| "/".into());
    context.admission.open(&export);
    let server = Server::new(context);
    let warm = (std::env::var("MNTR_NFS_WARM").as_deref() != Ok("0")).then(|| mntr_nfs::warming::start(&server, |outcome| eprintln!("{}", mntr_nfs::warming::describe(&outcome))));
    let stop = server.stopper();
    thread::spawn(move || {
        while !SIGNALLED.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(100));
        }
        stop.store(true, Ordering::SeqCst);
    });
    server.serve(listener)?;
    if let Some(warm) = warm {
        let _ = warm.join();
    }
    let context = server.into_context().ok_or("requests still hold the volume")?;
    let fs = Arc::try_unwrap(context.fs).map_err(|_| "the volume is still shared")?;
    fs.unmount()?;
    eprintln!("mntr-nfs stopped; volume closed cleanly; device flushes {}", FLUSHES.load(Ordering::Relaxed));
    Ok(())
}

struct SlowDevice {
    inner: Arc<dyn BlockDevice>,
    delay: Duration,
}

impl BlockDevice for SlowDevice {
    fn block_size(&self) -> u64 {
        self.inner.block_size()
    }

    fn size(&self) -> u64 {
        self.inner.size()
    }

    fn read_blocks(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
        self.inner.read_blocks(offset, buf)
    }

    fn write_blocks(&self, offset: u64, buf: &[u8]) -> std::io::Result<()> {
        if buf.len() >= 64 << 10 {
            thread::sleep(self.delay);
        }
        self.inner.write_blocks(offset, buf)
    }

    fn flush(&self) -> std::io::Result<()> {
        FLUSHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        thread::sleep(self.delay * 3);
        self.inner.flush()
    }
}
