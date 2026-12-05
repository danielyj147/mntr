use std::os::unix::fs::MetadataExt;

use mntr_nfs::rpc::Credentials;

const FALLBACK: Credentials = Credentials { uid: 501, gid: 20 };

#[repr(C)]
struct PasswdHead {
    name: *const i8,
    password: *const i8,
    uid: u32,
    gid: u32,
}

unsafe extern "C" {
    fn getpwuid(uid: u32) -> *const PasswdHead;
    fn geteuid() -> u32;
}

pub fn is_root() -> bool {
    unsafe { geteuid() == 0 }
}

pub fn logged_in_user() -> Option<u32> {
    std::fs::metadata("/dev/console").ok().map(|console| console.uid()).filter(|&uid| uid != 0)
}

pub fn console_user() -> Credentials {
    let Ok(console) = std::fs::metadata("/dev/console") else { return FALLBACK };
    let uid = console.uid();
    if uid == 0 {
        return FALLBACK;
    }
    let entry = unsafe { getpwuid(uid) };
    let gid = if entry.is_null() { FALLBACK.gid } else { unsafe { (*entry).gid } };
    Credentials { uid, gid }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_user_matches_the_session_owner() {
        let owner = console_user();
        let console = std::fs::metadata("/dev/console").unwrap();
        assert_eq!(owner.uid, console.uid());
        assert_ne!(owner.gid, 0);
    }
}
