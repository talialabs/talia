//! When the server is told that the user has seen the open thread, so that "Done" and "Failed" go:
//! `createThreadVisitTracker`.
//!
//! A visit that fails is not said again at once (finding 284: a login that may only read told the
//! server some sixty times a second). One the login may not say waits for a newer answer or a new
//! connection; any other failure waits longer each time, and ends.

use crate::rpc::Refusal;
use crate::shell::Watermarks;
use crate::time::{Millis, millis};

/// `VISIT_DISPATCH_THROTTLE_MS`: a running turn changes its thread several times a second.
pub const THROTTLE: Millis = 60_000;
/// How long a failed visit waits before it is said again. After the last it is left alone.
pub const RETRIES: [Millis; 5] = [2_000, 4_000, 8_000, 16_000, 32_000];

/// What was told of the thread on the screen.
#[derive(Debug, Default)]
pub struct Visits {
    thread: String,
    told: Millis,
    sent_at: Millis,
    /// When the last answer had ended as the last visit was sent.
    completed: Option<Millis>,
    failures: usize,
    retry: Retry,
}

#[derive(Debug, Default, Clone, Copy)]
enum Retry {
    #[default]
    NotWaiting,
    /// A visit failed: the wait starts with the next look.
    Owed,
    At(Millis),
    Never,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Due {
    Nothing,
    Send { visited_at: String, opened: bool },
    At(Millis),
}

impl Visits {
    /// No thread is on the screen: the next one counts as opened.
    pub fn leave(&mut self) {
        self.thread.clear();
    }

    /// The visit was not taken.
    pub fn lost(&mut self, thread: &str, refusal: &Refusal) {
        if self.thread != thread {
            return;
        }
        self.told = 0;
        self.failures += 1;
        let denied = refusal.tag == "EnvironmentAuthorizationError";
        self.retry = if denied || self.failures > RETRIES.len() {
            Retry::Never
        } else {
            Retry::Owed
        };
    }

    /// The server took a visit.
    pub fn arrived(&mut self, thread: &str) {
        if self.thread == thread {
            self.forget_failures();
        }
    }

    /// The connection is gone: what was not taken over it is said once more over the next.
    pub fn disconnected(&mut self) {
        if self.failures > 0 {
            self.forget_failures();
            self.told = 0;
            self.sent_at -= THROTTLE;
        }
    }

    fn forget_failures(&mut self) {
        self.failures = 0;
        self.retry = Retry::NotWaiting;
    }

    /// What is to be told about `thread`, which the user can see now.
    pub fn due(&mut self, thread: &str, marks: &Watermarks, now: Millis) -> Due {
        let Some(updated) = millis(&marks.updated) else {
            return Due::Nothing;
        };
        let send = |opened| Due::Send {
            visited_at: marks.updated.clone(),
            opened,
        };
        let completed = marks.completed.as_deref().and_then(millis);
        if self.thread != thread {
            thread.clone_into(&mut self.thread);
            self.forget_failures();
            (self.told, self.sent_at, self.completed) = (updated, now, completed);
            return send(true);
        }
        let visited = marks.visited.as_deref().and_then(millis);
        // Seen already: a "Mark unread" since then stays.
        if visited.is_some_and(|visited| visited >= updated) {
            self.told = self.told.max(updated);
        }
        if self.told >= updated {
            return Due::Nothing;
        }
        if completed > self.completed {
            self.forget_failures();
        }
        match self.retry {
            Retry::NotWaiting => {}
            Retry::Never => return Due::Nothing,
            Retry::Owed => {
                let at = now + RETRIES[self.failures - 1];
                self.retry = Retry::At(at);
                return Due::At(at);
            }
            Retry::At(at) if now < at => return Due::At(at),
            Retry::At(_) => {
                self.retry = Retry::NotWaiting;
                (self.told, self.sent_at, self.completed) = (updated, now, completed);
                return send(false);
            }
        }
        let unseen = completed.is_some_and(|done| visited.is_none_or(|seen| seen < done));
        if unseen || now - self.sent_at >= THROTTLE {
            (self.told, self.sent_at, self.completed) = (updated, now, completed);
            return send(false);
        }
        Due::At(self.sent_at + THROTTLE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marks(updated: &str, visited: Option<&str>, completed: Option<&str>) -> Watermarks {
        let at = |second: &str| format!("2026-12-22T10:00:{second}.000Z");
        Watermarks {
            updated: at(updated),
            visited: visited.map(at),
            completed: completed.map(at),
        }
    }

    #[test]
    fn a_thread_is_told_when_it_opens_when_an_answer_ends_and_else_once_a_minute() {
        let mut visits = Visits::default();
        let sent = |due: Due| match due {
            Due::Send { visited_at, opened } => (visited_at[17..19].to_owned(), opened),
            other => panic!("{other:?}"),
        };
        let first = visits.due("one", &marks("01", Some("01"), None), 1_000);
        assert_eq!(sent(first), ("01".into(), true));
        assert_eq!(
            visits.due("one", &marks("01", Some("01"), None), 2_000),
            Due::Nothing
        );
        // The turn runs.
        let running = visits.due("one", &marks("05", Some("01"), None), 5_000);
        assert_eq!(running, Due::At(1_000 + THROTTLE));
        // It ends: said at once.
        let done = visits.due("one", &marks("09", Some("01"), Some("09")), 9_000);
        assert_eq!(sent(done), ("09".into(), false));
        assert_eq!(
            visits.due("one", &marks("09", Some("01"), Some("09")), 9_100),
            Due::Nothing,
            "before the server has answered"
        );
        // Marked unread while it is open: it stays unread.
        let unread = marks("09", Some("08"), Some("09"));
        assert_eq!(visits.due("one", &unread, 90_000), Due::Nothing);
        let later = visits.due("one", &marks("20", Some("09"), Some("09")), 90_000);
        assert_eq!(sent(later), ("20".into(), false));
        let failed = Refusal {
            tag: "OrchestrationV2DispatchCommandError".into(),
            text: String::new(),
        };
        visits.lost("one", &failed);
        let waits = visits.due("one", &marks("20", Some("09"), Some("09")), 160_000);
        assert_eq!(waits, Due::At(160_000 + RETRIES[0]));
        let again = visits.due("one", &marks("20", Some("09"), Some("09")), 162_000);
        assert_eq!(sent(again), ("20".into(), false));
        visits.leave();
        let back = visits.due("one", &marks("20", Some("20"), Some("09")), 161_000);
        assert_eq!(sent(back), ("20".into(), true));
    }
}
