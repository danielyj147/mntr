use mntr_control::access;
use mntr_control::config::Config;
use mntr_control::corefoundation::CFRunLoopRun;
use mntr_control::daemon::{Daemon, Job};
use mntr_control::{arbitration, power, requests};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

static STOPPING: AtomicBool = AtomicBool::new(false);
const SIGTERM: i32 = 15;
const SIGINT: i32 = 2;
const SHUTDOWN_DEADLINE: Duration = Duration::from_secs(60);

unsafe extern "C" {
    fn signal(signal: i32, handler: extern "C" fn(i32)) -> usize;
}

extern "C" fn on_signal(_: i32) {
    STOPPING.store(true, Ordering::SeqCst);
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some(access::CHECK_FLAG) {
        let access = access::of_this_process();
        println!("Full Disk Access: {}", access.word());
        if let Some(device) = std::env::args().nth(2) {
            println!("open {device}: {}", std::fs::File::open(&device).map_or_else(|e| e.to_string(), |_| "ok".into()));
        }
        std::process::exit(access.exit_code());
    }
    let config = Config::from_environment();
    if let Err(e) = std::fs::create_dir_all(&config.state_dir) {
        eprintln!("mntr-daemon: cannot create {}: {e}", config.state_dir.display());
        std::process::exit(1);
    }
    let daemon = Daemon::start(config);
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        let said = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        daemon.log.write(&format!("panic in {}{place}: {said}", std::thread::current().name().unwrap_or("a worker thread")));
        eprintln!("mntr-daemon panic{place}: {said}");
    }));
    daemon.log.write(&format!("mntr-daemon {} started as pid {}", env!("CARGO_PKG_VERSION"), std::process::id()));
    arbitration::watch(daemon);
    if let Err(e) = power::watch(daemon) {
        daemon.log.write(&format!("sleep handling unavailable: {e}"));
    }
    if let Err(e) = requests::serve(daemon) {
        daemon.log.write(&format!("control socket unavailable: {e}"));
    }
    unsafe {
        signal(SIGTERM, on_signal);
        signal(SIGINT, on_signal);
    }
    std::thread::spawn(move || {
        while !STOPPING.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
        }
        let (done, finished) = mpsc::channel();
        daemon.submit(Job::Shutdown { done });
        match finished.recv_timeout(SHUTDOWN_DEADLINE) {
            Ok(()) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => daemon.log.write("shutdown ran past its deadline; exiting anyway"),
            Err(mpsc::RecvTimeoutError::Disconnected) => daemon.log.write("the job thread is gone; exiting without closing volumes"),
        }
        std::process::exit(0);
    });
    daemon.first_jobs();
    unsafe { CFRunLoopRun() };
}
