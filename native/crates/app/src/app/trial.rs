//! What `scripts/mac-run` asks of the built app through `TALIA_APP_TRIAL`, on a machine where
//! nobody can click or look: that it says on stderr what the server has answered, and with
//! `new-thread` that it goes on to the new-thread page. Without the variable nothing happens.
//!
//! In a build for the trial of the update ([`TRIAL`]) `update` presses the arrow once a version is
//! ready. In every other build it does nothing.

use talia_native_client::updater::signature::TRIAL;

use super::Main;

/// The variable, read once a view has arrived.
const NAME: &str = "TALIA_APP_TRIAL";

/// Whether an update that is ready is installed without a press.
pub(super) fn updates() -> bool {
    TRIAL && std::env::var(NAME).is_ok_and(|trial| trial == "update")
}

impl Main {
    /// After a view from the server is shown; the two flags say what was there before it.
    pub(super) fn tell_trial(&mut self, was_loaded: bool, was_there: bool) {
        let Ok(trial) = std::env::var(NAME) else {
            return;
        };
        if !was_loaded && self.view.shell.loaded {
            let threads = self.view.shell.threads.len();
            eprintln!("talia: connected, {threads} threads listed");
            if trial == "new-thread" {
                self.new_thread();
                eprintln!("talia: on the new-thread page");
            }
        }
        if !was_there && self.thread().is_some() {
            eprintln!("talia: a thread is open");
        }
    }
}
