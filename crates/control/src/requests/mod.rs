use std::fs::{self, Permissions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::thread;
use std::time::Duration;

use crate::config::Config;
use crate::daemon::{Daemon, Job};
use crate::power::Sleeper;
use crate::writes::Writes;

const MOUNT_DEADLINE: Duration = Duration::from_secs(180);

pub fn serve(daemon: &'static Daemon) -> io::Result<()> {
    let path = daemon.config.socket_path();
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, Permissions::from_mode(0o666))?;
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            thread::spawn(move || {
                if let Err(e) = answer(daemon, stream) {
                    daemon.log.write(&format!("control request failed: {e}"));
                }
            });
        }
    });
    Ok(())
}

unsafe extern "C" {
    fn getpeereid(socket: i32, uid: *mut u32, gid: *mut u32) -> i32;
}

fn peer_uid(stream: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let (mut uid, mut gid) = (u32::MAX, u32::MAX);
    (unsafe { getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) } == 0).then_some(uid)
}

fn answer(daemon: &'static Daemon, mut stream: UnixStream) -> io::Result<()> {
    let peer = peer_uid(&stream);
    let trusted = peer.is_some_and(|uid| uid == 0 || uid == crate::owner::console_user().uid);
    let root = peer == Some(0);
    let mut reader = BufReader::new(stream.try_clone()?);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let text = match respond(daemon, &line, trusted, root) {
            Ok(said) => format!("ok\n{said}\n"),
            Err(said) => format!("error\n{said}\n"),
        };
        stream.write_all(text.as_bytes())?;
    }
}

fn respond(daemon: &'static Daemon, line: &str, trusted: bool, root: bool) -> Result<String, String> {
    if let Some(rest) = line.trim_end_matches('\n').strip_prefix("dot-clean\t") {
        if !trusted {
            return Err("only the logged-in user or root may change files with dot-clean".into());
        }
        let (recursive, path) = rest.split_once('\t').ok_or("dot-clean needs a mode and a path")?;
        return daemon.dot_clean(std::path::Path::new(path), recursive == "recursive");
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    match words[..] {
        ["flush", id] if is_device_id(id) => daemon.flush(id),
        ["access"] => Ok(daemon.access().word().to_string()),
        ["writes"] => Ok(daemon.writes().describe()),
        ["writes", _] if !root => Err("changing the write mode needs root: sudo mntr writes standard|strict".into()),
        ["writes", word] => daemon.set_writes(Writes::parse(word).ok_or_else(|| format!("{word:?} is not a write mode; use standard or strict"))?),
        ["mount"] => daemon.ask(|reply| Job::TakeAll { reply: Some(reply), bounce: true }, MOUNT_DEADLINE),
        ["mount", id] if is_device_id(id) => daemon.ask(|reply| Job::Take { id: id.to_string(), reply: Some(reply), bounce: true }, MOUNT_DEADLINE),
        ["mount", other] => Err(format!("{other:?} is not a device identifier like disk4s2")),
        ["eject", id] if is_device_id(id) => daemon.ask(|reply| Job::Eject { id: id.to_string(), reply }, MOUNT_DEADLINE),
        ["sleep-drill"] if daemon.config.drills => {
            daemon.will_sleep();
            let (done, finished) = std::sync::mpsc::channel();
            daemon.submit(Job::Wake { done: Some(done) });
            finished.recv_timeout(MOUNT_DEADLINE).map(|_| "slept and woke".to_string()).map_err(|_| "wake did not finish".to_string())
        }
        _ => Err(format!("unknown request {:?}", line.trim())),
    }
}

pub fn is_device_id(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("disk") else {
        return false;
    };
    !rest.is_empty() && rest.split('s').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

pub fn ask(config: &Config, request: &str) -> Result<String, String> {
    ask_within(config, request, MOUNT_DEADLINE + Duration::from_secs(10))
}

pub fn ask_within(config: &Config, request: &str, deadline: Duration) -> Result<String, String> {
    let path = config.socket_path();
    let mut stream = UnixStream::connect(&path).map_err(|e| format!("mntr-daemon is not reachable at {} ({e}); is it installed?", path.display()))?;
    stream.set_read_timeout(Some(deadline)).map_err(|e| e.to_string())?;
    stream.write_all(format!("{request}\n").as_bytes()).map_err(|e| e.to_string())?;
    stream.shutdown(std::net::Shutdown::Write).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply).map_err(|e| e.to_string())?;
    match reply.split_once('\n') {
        Some(("ok", said)) => Ok(said.trim_end().to_string()),
        Some(("error", said)) => Err(said.trim_end().to_string()),
        _ => Err(format!("unexpected reply {reply:?}")),
    }
}

pub fn daemon_is_running(config: &Config) -> bool {
    UnixStream::connect(config.socket_path()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_identifiers() {
        for good in ["disk4", "disk4s2", "disk3s3s1"] {
            assert!(is_device_id(good), "{good}");
        }
        for bad in ["disk", "disks2", "disk4s", "disk4s2;rm", "/dev/disk4", "disk4 s2", "ssd1"] {
            assert!(!is_device_id(bad), "{bad}");
        }
    }
}
