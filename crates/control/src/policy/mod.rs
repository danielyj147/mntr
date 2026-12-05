use ntfs::volume::Health;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    ReadWrite,
    ReadOnly(String),
    LeaveToApple(String),
}

pub fn plan(health: Result<&Health, &str>) -> Plan {
    match health {
        Err(problem) => Plan::LeaveToApple(format!("mntr could not read the volume ({problem})")),
        Ok(health) => match health.writable() {
            Ok(()) => Plan::ReadWrite,
            Err(reason) => Plan::ReadOnly(reason),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ntfs::volume::{HibernationState, JournalState};

    fn health(journal: JournalState, hibernation: HibernationState, dirty: bool) -> Health {
        Health { label: "X".into(), version: (3, 1), dirty, journal, hibernation }
    }

    #[test]
    fn hibernated_and_fast_startup_stay_read_only_with_a_reason() {
        let hibernated = plan(Ok(&health(JournalState::Clean, HibernationState::Hibernated, false)));
        assert!(matches!(hibernated, Plan::ReadOnly(ref r) if r.contains("hibernated")));
        let fast = plan(Ok(&health(JournalState::FastStartup, HibernationState::NotHibernated, false)));
        assert!(matches!(fast, Plan::ReadOnly(ref r) if r.contains("Fast Startup")));
    }

    #[test]
    fn plain_dirty_is_writable_because_the_session_clears_it() {
        assert_eq!(plan(Ok(&health(JournalState::Clean, HibernationState::NotHibernated, true))), Plan::ReadWrite);
    }

    #[test]
    fn unreadable_volumes_go_to_apple() {
        assert!(matches!(plan(Err("bad boot sector")), Plan::LeaveToApple(_)));
    }
}
