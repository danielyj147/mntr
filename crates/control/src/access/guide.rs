use std::time::{Duration, Instant};

use super::{Access, HOW_TO_GRANT, SETTINGS_PANE};
use crate::config::Config;
use crate::install::{self, LIBEXEC};
use crate::notify;
use crate::owner;
use crate::requests;

const POLL: Duration = Duration::from_secs(1);
const RESTART_EVERY: Duration = Duration::from_secs(30);

fn asked(config: &Config) -> Result<Access, String> {
    requests::ask(config, "access").map(|word| Access::parse(word.trim()))
}

pub fn report(config: &Config) -> Result<String, String> {
    Ok(format!("Full Disk Access: {}", asked(config)?.word()))
}

fn restart_is_mine(config: &Config) -> bool {
    owner::is_root() && config.state_dir == Config::installed().state_dir
}

pub fn wait_until_granted(config: &Config) -> Result<String, String> {
    let mut guided = false;
    let mut since_restart = Instant::now();
    loop {
        match asked(config) {
            Ok(Access::Granted) => return Ok(format!("Full Disk Access: granted.\n{}\nNTFS drives you plug in appear in Finder, writable.", attached(config))),
            Ok(Access::Unknown) if !guided => return Err("could not tell whether mntr-daemon has Full Disk Access; see `mntr logs`".into()),
            Err(problem) if !guided => return Err(problem),
            Ok(Access::Missing) if !guided => {
                guided = true;
                let daemon = format!("{LIBEXEC}/mntr-daemon");
                println!("One more step: macOS only lets mntr open drives after you allow it.");
                println!("  1. System Settings > Privacy & Security > Full Disk Access is opening now.");
                println!("  2. Drag mntr-daemon from the Finder window into that list, or click +, press Cmd-Shift-G and enter {daemon}");
                println!("  3. Make sure its switch is on. If mntr-daemon is already listed, remove it with - and add it again.");
                println!("Waiting for the permission (Ctrl-C to finish later with `mntr access --wait`)...");
                if config.desktop {
                    notify::open(&[SETTINGS_PANE]);
                    notify::open(&["-R", &daemon]);
                }
            }
            Ok(Access::Missing) if since_restart.elapsed() >= RESTART_EVERY && restart_is_mine(config) => {
                let _ = install::restart_daemon();
                since_restart = Instant::now();
                install::wait_for_daemon(config)?;
            }
            _ => {}
        }
        std::thread::sleep(POLL);
    }
}

fn attached(config: &Config) -> String {
    requests::ask(config, "mount").unwrap_or_else(|problem| format!("mntr could not take over the attached drives: {problem}"))
}

pub fn hint() -> String {
    format!("mntr-daemon has no Full Disk Access, so drives stay read-only: {HOW_TO_GRANT}, or run `mntr access --wait`")
}
