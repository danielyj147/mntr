use std::process::{Command, Stdio};

use crate::owner;

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn tell(title: &str, message: &str) {
    let script = format!("display notification {} with title {}", quoted(message), quoted(title));
    as_logged_in_user(&["/usr/bin/osascript", "-e", &script]);
}

pub fn open(arguments: &[&str]) {
    let mut command = vec!["/usr/bin/open"];
    command.extend_from_slice(arguments);
    as_logged_in_user(&command);
}

fn as_logged_in_user(command: &[&str]) {
    if !owner::is_root() {
        return detach(Command::new(command[0]).args(&command[1..]));
    }
    let Some(uid) = owner::logged_in_user() else { return };
    let uid = uid.to_string();
    let user = format!("#{uid}");
    let mut arguments = vec!["asuser", uid.as_str(), "/usr/bin/sudo", "-u", user.as_str()];
    arguments.extend_from_slice(command);
    detach(Command::new("/bin/launchctl").args(&arguments));
}

fn detach(command: &mut Command) {
    if let Ok(mut child) = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_survive_applescript() {
        assert_eq!(quoted(r#"say "hi" \ bye"#), r#""say \"hi\" \\ bye""#);
    }
}
