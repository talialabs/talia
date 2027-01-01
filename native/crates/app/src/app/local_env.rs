//! "Local environment": whether this app runs a server on this computer. Turned off, it stops the
//! one it started and starts none, until it is turned on again (`LocalEnvironmentSetting.tsx`).
//! A server installed as a service is not the app's and keeps running.

use super::notices::Notice;
use super::settings::Page;
use super::{App, Main};

#[derive(Default)]
pub struct State {
    /// The question before a change is shown.
    pub asking: bool,
}

impl App {
    /// Whether there is a program of a server, and so something to turn on and off.
    #[must_use]
    pub fn local_environment_offered(&self) -> bool {
        self.here.config.is_some()
    }

    #[must_use]
    pub fn local_environment_on(&self) -> bool {
        !self.store.local_off()
    }

    /// Whether the app looks after a server on this computer now.
    #[must_use]
    pub fn runs_here(&self) -> bool {
        self.here.looked_after()
    }

    pub fn ask_local_environment(&mut self, ask: bool) {
        self.local_env.asking = ask;
    }

    /// A question that was not answered on its page is not there to be answered later.
    pub(super) fn follow_local_question(&mut self) -> bool {
        let page = self.main().and_then(Main::settings_page);
        self.local_env.asking
            && page != Some(Page::Environments)
            && std::mem::take(&mut self.local_env.asking)
    }

    /// Turns it on or off, and does so at once.
    pub fn set_local_environment(&mut self, on: bool) {
        self.local_env.asking = false;
        if let Err(why) = self.store.set_local_off(!on) {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error("Couldn't change this setting.").text(why.to_string()));
            }
            return;
        }
        if on {
            self.start_here();
        } else {
            self.stop_here();
            self.here.forget();
        }
    }
}
