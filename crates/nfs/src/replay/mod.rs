use std::collections::{HashMap, VecDeque};
use std::sync::{Condvar, Mutex};

const REMEMBERED: usize = 4096;

enum State {
    Running,
    Answered(Vec<u8>),
}

pub enum Seen {
    New,
    Answered(Vec<u8>),
}

type Caller = (u32, u32);

#[derive(Default)]
pub struct Replies {
    inner: Mutex<(HashMap<Caller, State>, VecDeque<Caller>)>,
    answered: Condvar,
}

impl Replies {
    pub fn begin(&self, xid: u32, procedure: u32) -> Seen {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        while let Some(State::Running) = guard.0.get(&(xid, procedure)) {
            guard = self.answered.wait(guard).unwrap_or_else(|p| p.into_inner());
        }
        let (states, order) = &mut *guard;
        if let Some(State::Answered(reply)) = states.get(&(xid, procedure)) {
            return Seen::Answered(reply.clone());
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
        self.answered.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn repeats_answers() {
        let replies = Replies::default();
        assert!(matches!(replies.begin(7, 12), Seen::New));
        replies.finish(7, 12, b"done");
        assert!(matches!(replies.begin(7, 12), Seen::Answered(r) if r == b"done"));
        assert!(matches!(replies.begin(8, 12), Seen::New));
    }

    #[test]
    fn a_duplicate_in_flight_waits_for_the_original_answer() {
        let replies = Arc::new(Replies::default());
        assert!(matches!(replies.begin(7, 12), Seen::New));
        let duplicate = {
            let replies = replies.clone();
            std::thread::spawn(move || match replies.begin(7, 12) {
                Seen::Answered(reply) => reply,
                Seen::New => b"ran twice".to_vec(),
            })
        };
        std::thread::sleep(Duration::from_millis(100));
        assert!(!duplicate.is_finished());
        replies.finish(7, 12, b"done");
        assert_eq!(duplicate.join().unwrap(), b"done");
    }
}
