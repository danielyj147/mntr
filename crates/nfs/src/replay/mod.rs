use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

const REMEMBERED: usize = 4096;

enum State {
    Running,
    Answered(Vec<u8>),
}

pub enum Seen {
    New,
    StillRunning,
    Answered(Vec<u8>),
}

type Caller = (u32, u32);

#[derive(Default)]
pub struct Replies {
    inner: Mutex<(HashMap<Caller, State>, VecDeque<Caller>)>,
}

impl Replies {
    pub fn begin(&self, xid: u32, procedure: u32) -> Seen {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let (states, order) = &mut *guard;
        match states.get(&(xid, procedure)) {
            Some(State::Running) => return Seen::StillRunning,
            Some(State::Answered(reply)) => return Seen::Answered(reply.clone()),
            None => {}
        }
        states.insert((xid, procedure), State::Running);
        order.push_back((xid, procedure));
        while order.len() > REMEMBERED {
            if let Some(oldest) = order.pop_front() {
                states.remove(&oldest);
            }
        }
        Seen::New
    }

    pub fn finish(&self, xid: u32, procedure: u32, reply: &[u8]) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(state) = guard.0.get_mut(&(xid, procedure)) {
            *state = State::Answered(reply.to_vec());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_answers_and_drops_duplicates_in_flight() {
        let replies = Replies::default();
        assert!(matches!(replies.begin(7, 12), Seen::New));
        assert!(matches!(replies.begin(7, 12), Seen::StillRunning));
        replies.finish(7, 12, b"done");
        assert!(matches!(replies.begin(7, 12), Seen::Answered(r) if r == b"done"));
        assert!(matches!(replies.begin(8, 12), Seen::New));
    }
}
