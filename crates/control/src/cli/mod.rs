use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

use crate::access::{Access, guide};
use crate::config::Config;
use crate::disks::{self, Driver};
use crate::install;
use crate::logs;
use crate::mounting;
use crate::requests;
use crate::snapshot::{self, Entry, State};
use crate::trash;

const USAGE: &str = "usage: mntr status | mount [diskXsY] | eject <volume> | trash <paths...> | trash --list | trash --restore <name> | trash --empty | dot-clean [--recursive] <folder> | logs [-f] [lines] | access [--wait] | writes [standard|strict] | install [--no-wait] | uninstall | version";
const DOT_CLEAN_DEADLINE: Duration = Duration::from_secs(4 * 3600);

pub fn run(arguments: &[String]) -> Result<(), String> {
    let config = Config::from_environment();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match words[..] {
        ["status"] | [] => status(&config),
        ["mount"] => say(requests::ask(&config, "mount")),
        ["mount", id] => say(requests::ask(&config, &format!("mount {}", id.trim_start_matches("/dev/")))),
        ["eject", name] => eject(&config, name),
        ["logs"] => logs(&config, 40, false),
        ["logs", "-f"] => logs(&config, 20, true),
        ["logs", count] | ["logs", "-n", count] => logs(&config, count.parse().map_err(|_| USAGE.to_string())?, false),
        ["trash", "--list"] => lines(Ok(trash::list())),
        ["trash", "--empty"] => say(trash::empty()),
        ["trash", "--restore", name] => say(trash::restore(name)),
        ["trash", ..] if words.len() > 1 => trashed(&config, trash::trash(&arguments[1..])),
        ["dot-clean", folder] => dot_clean(&config, folder, false),
        ["dot-clean", "--recursive", folder] | ["dot-clean", folder, "--recursive"] => dot_clean(&config, folder, true),
        ["access"] => say(guide::report(&config)),
        ["access", "--wait"] => say(guide::wait_until_granted(&config)),
        ["writes"] => say(requests::ask(&config, "writes")),
        ["writes", mode] => say(requests::ask(&config, &format!("writes {mode}"))),
        ["version" | "--version" | "-V"] => {
            println!("mntr {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        ["install"] => {
            lines(install::install(&config))?;
            install::wait_for_daemon(&config)?;
            say(guide::wait_until_granted(&config))
        }
        ["install", "--no-wait"] => {
            lines(install::install(&config))?;
            install::wait_for_daemon(&config)?;
            say(guide::report(&config))
        }
        ["uninstall"] => lines(install::uninstall(&config)),
        ["help" | "-h" | "--help"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn say(outcome: Result<String, String>) -> Result<(), String> {
    println!("{}", outcome?);
    Ok(())
}

fn trashed(config: &Config, outcome: Result<Vec<String>, String>) -> Result<(), String> {
    if let Err(problem) = &outcome
        && config.desktop
        && !std::io::IsTerminal::is_terminal(&std::io::stderr())
    {
        let quoted = problem.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = std::process::Command::new("/usr/bin/osascript").args(["-e", &format!("display notification \"{quoted}\" with title \"mntr trash failed\"")]).status();
    }
    lines(outcome)
}

fn lines(outcome: Result<Vec<String>, String>) -> Result<(), String> {
    for line in outcome? {
        println!("{line}");
    }
    Ok(())
}

pub fn rows(config: &Config, recorded: &[Entry], present: &[disks::Disk]) -> Vec<[String; 5]> {
    let mut rows = Vec::new();
    for disk in present {
        let known = recorded.iter().find(|e| e.id == disk.id);
        let (state, reason) = match (&disk.driver, known) {
            (Driver::Mntr { writable: true }, _) => (State::ReadWrite.word().to_string(), String::new()),
            (Driver::Mntr { writable: false }, known) => (State::ReadOnly.word().to_string(), known.map(|e| e.reason.clone()).unwrap_or_default()),
            (Driver::Apple { writable }, known) => (
                if *writable { "macos read-write" } else { "macos read-only" }.to_string(),
                known.map(|e| e.reason.clone()).unwrap_or_else(|| format!("mounted by the macOS {} driver, not by mntr", config.claimed_kinds.join("/"))),
            ),
            (Driver::Unmounted, known) => (known.map_or(State::Unmounted.word(), |e| e.state.word()).to_string(), known.map(|e| e.reason.clone()).unwrap_or_default()),
        };
        let recorded_point = known.map(|e| e.mount_point.clone()).filter(|p| !p.is_empty());
        let point = disk.mount_point.clone().or(recorded_point).unwrap_or_else(|| "-".into());
        rows.push([disk.label.clone(), disk.id.clone(), state, point, reason]);
    }
    rows
}

fn status(config: &Config) -> Result<(), String> {
    let running = requests::daemon_is_running(config);
    println!("mntr-daemon: {}", if running { "running" } else { "not running" });
    if running && requests::ask(config, "access").is_ok_and(|word| Access::parse(word.trim()) == Access::Missing) {
        println!("{}", guide::hint());
    }
    if let Some(writes) = running.then(|| requests::ask(config, "writes").ok()).flatten() {
        println!("{}", writes.split(" (").next().unwrap_or_default().trim());
    }
    let recorded = snapshot::read(&config.snapshot_path()).map_err(|e| e.to_string())?;
    let present = disks::claimed(config)?;
    let present: Vec<_> = present.into_iter().filter(|d| config.wants_source(d.is_disk_image())).collect();
    if present.is_empty() {
        println!("no NTFS volumes attached");
        return Ok(());
    }
    let header = ["VOLUME", "DEVICE", "STATE", "MOUNTED AT", "NOTE"].map(String::from);
    let table: Vec<[String; 5]> = std::iter::once(header).chain(rows(config, &recorded, &present)).collect();
    let widths: Vec<usize> = (0..4).map(|c| table.iter().map(|r| r[c].chars().count()).max().unwrap_or(0)).collect();
    for row in table {
        let mut line = String::new();
        for (column, width) in widths.iter().enumerate() {
            line.push_str(&format!("{:<width$}  ", row[column], width = width));
        }
        line.push_str(&row[4]);
        println!("{}", line.trim_end());
    }
    Ok(())
}

fn dot_clean(config: &Config, folder: &str, recursive: bool) -> Result<(), String> {
    let path = std::path::absolute(folder).map_err(|e| format!("{folder}: {e}"))?;
    if !path.is_dir() {
        return Err(format!("{} is not a folder", path.display()));
    }
    let mode = if recursive { "recursive" } else { "folder" };
    say(requests::ask_within(config, &format!("dot-clean\t{mode}\t{}", path.display()), DOT_CLEAN_DEADLINE))
}

fn eject(config: &Config, name: &str) -> Result<(), String> {
    let disk = disks::find(config, name)?;
    if requests::daemon_is_running(config) {
        return say(requests::ask(config, &format!("eject {}", disk.id)));
    }
    mounting::flush_everything();
    mounting::eject(&disk.id)?;
    println!("{} ({}) ejected; it is safe to unplug", disk.label, disk.id);
    Ok(())
}

fn logs(config: &Config, count: usize, follow: bool) -> Result<(), String> {
    let path = &config.log_path;
    for line in logs::tail(path, count).map_err(|e| format!("{}: {e}", path.display()))? {
        println!("{line}");
    }
    if !follow {
        return Ok(());
    }
    let mut offset = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if size < offset {
            offset = 0;
        }
        if size == offset {
            continue;
        }
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
        let mut fresh = String::new();
        file.read_to_string(&mut fresh).map_err(|e| e.to_string())?;
        print!("{fresh}");
        offset = size;
    }
}
