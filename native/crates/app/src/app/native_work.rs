//! The window "Subagent work": what the helpers of an Antigravity subagent did. It is read when it
//! is opened and on "Refresh", as they go on working between two looks.

use talia_native_client::native_work::{Helper, helpers, read, refused};

use super::Main;

#[derive(Clone, Debug, Default)]
pub struct Open {
    /// The subagent's thread.
    thread: String,
    /// Which request is the newest, while its answer is out.
    asked: Option<u64>,
    /// What the last answer said.
    pub found: Option<Result<Vec<Helper>, String>>,
}

#[derive(Default)]
pub struct State {
    open: Option<Open>,
    tries: u64,
}

impl Main {
    #[must_use]
    pub fn native_work(&self) -> Option<&Open> {
        self.native_work.open.as_ref()
    }

    pub fn open_native_work(&mut self, thread: &str) {
        self.native_work.open = Some(Open {
            thread: thread.to_owned(),
            ..Open::default()
        });
        self.ask_native_work();
    }

    pub fn close_native_work(&mut self) {
        self.native_work.open = None;
    }

    /// The window is of a thread that is left: it does not stand over the next one.
    pub(super) fn leave_native_work(&mut self) {
        if self.native_work.open.is_some() {
            self.close_native_work();
        }
    }

    /// Asks for the work of the window that is open. What it showed stays until the answer.
    pub fn ask_native_work(&mut self) {
        self.native_work.tries += 1;
        let number = self.native_work.tries;
        let Some(open) = &mut self.native_work.open else {
            return;
        };
        open.asked = Some(number);
        let call = read(&open.thread);
        self.call(call, move |main, answer| {
            let open = main.native_work.open.as_mut();
            let Some(open) = open.filter(|open| open.asked == Some(number)) else {
                return;
            };
            open.asked = None;
            open.found = Some(match answer {
                Ok(answer) => helpers(&answer).ok_or_else(|| "The answer was not read.".to_owned()),
                Err(refusal) => Err(refused(&refusal.tag, &refusal.text)),
            });
        });
    }
}

impl Open {
    #[must_use]
    pub fn is_asking(&self) -> bool {
        self.asked.is_some()
    }
}
