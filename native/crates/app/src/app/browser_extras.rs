//! What a browser tab of the panel asks of the person besides its pictures (files, a sign-in, a
//! download to keep), and where the agent's pointer is.
//!
//! It hears the tab's socket beside `app/browser.rs`. The files themselves are read and written
//! only by `talia_native_client::browser_files`.

use std::path::{Path, PathBuf};

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Refusal;
use talia_native_client::browser_extras::{
    self, Chooser, Download, Said, download_path, upload_path,
};
use talia_native_client::browser_files::Job;
use talia_native_client::time::Millis;

use super::Main;

/// The web app's: how long the pointer stays bright after it moved.
const POINTER_ACTIVE: Millis = 700;
/// Downloads that are offered at once; the oldest goes.
const MOST_OFFERED: usize = 3;

/// A sign-in a page's server asks for, and what has been typed.
pub struct Asked {
    pub challenge: String,
    pub message: String,
    pub username: TextEdit,
    /// Masked; gone as soon as it is sent.
    pub password: TextEdit,
}

fn secret() -> TextEdit {
    TextEdit::new("").secure()
}

/// Where a download that is offered stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saving {
    Offered,
    Saving,
    Saved(PathBuf),
    Failed(String),
}

/// A download a tab has made.
pub struct Offered {
    pub thread: String,
    pub tab: String,
    pub download: Download,
    pub state: Saving,
}

/// The agent's pointer, in the page's points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    pub at: (f64, f64),
    pub click: bool,
    /// Moved less than a moment ago.
    pub active: bool,
    since: Millis,
}

#[derive(Default)]
pub struct State {
    /// The watched socket that the picker, the sign-in and the pointer are of.
    watch: u64,
    chooser: Option<Chooser>,
    /// The picker whose files are on their way.
    sending: Option<String>,
    sign_in: Option<Asked>,
    pointer: Option<Pointer>,
    pub offered: Vec<Offered>,
}

impl Main {
    /// The number of the watched socket, if what is kept here belongs to it.
    fn extras_live(&self) -> bool {
        self.browser_watched()
            .is_some_and(|(number, ..)| number == self.browser_extras.watch)
    }

    #[must_use]
    pub fn browser_chooser(&self) -> Option<&Chooser> {
        self.browser_extras
            .chooser
            .as_ref()
            .filter(|_| self.extras_live())
    }

    /// The files of the picker are on their way.
    #[must_use]
    pub fn browser_sending(&self) -> bool {
        self.browser_chooser()
            .is_some_and(|chooser| self.browser_extras.sending.as_ref() == Some(&chooser.id))
    }

    #[must_use]
    pub fn browser_sign_in(&self) -> Option<&Asked> {
        self.browser_extras
            .sign_in
            .as_ref()
            .filter(|_| self.extras_live())
    }

    /// The fields of the sign-in, for their editing.
    pub fn browser_sign_in_mut(&mut self) -> Option<&mut Asked> {
        self.browser_extras.sign_in.as_mut()
    }

    #[must_use]
    pub fn browser_pointer(&self) -> Option<Pointer> {
        self.browser_extras.pointer.filter(|_| self.extras_live())
    }

    /// A text message of the watched socket, before the panel reads it.
    pub(super) fn browser_extras_said(&mut self, message: &Value) {
        let Some((number, thread, tab)) = self.browser_watched() else {
            return;
        };
        let (thread, tab) = (thread.to_owned(), tab.to_owned());
        let now = self.now;
        let state = &mut self.browser_extras;
        if state.watch != number {
            state.watch = number;
            state.chooser = None;
            state.sign_in = None;
            state.pointer = None;
        }
        if let Some(asked) = browser_extras::sign_in(message) {
            match asked {
                None => state.sign_in = None,
                // The same question again: what is typed stays.
                Some(asked)
                    if state
                        .sign_in
                        .as_ref()
                        .is_some_and(|old| old.challenge == asked.challenge) => {}
                Some(asked) => {
                    state.sign_in = Some(Asked {
                        challenge: asked.challenge,
                        message: asked.message,
                        username: TextEdit::new(""),
                        password: secret(),
                    });
                }
            }
            if message["controller"] == "you" {
                state.pointer = None;
            }
            return;
        }
        if message["type"] == "pointer" {
            if let (Some(x), Some(y)) = (message["x"].as_f64(), message["y"].as_f64()) {
                state.pointer = Some(Pointer {
                    at: (x, y),
                    click: message["phase"] == "click",
                    active: true,
                    since: now,
                });
            }
            return;
        }
        match browser_extras::said(message) {
            Some(Said::Chooser(chooser)) => state.chooser = Some(chooser),
            Some(Said::ChooserClosed(id)) => {
                if state.chooser.as_ref().is_some_and(|open| open.id == id) {
                    state.chooser = None;
                }
            }
            Some(Said::Download(download)) => {
                // Every viewer of the tab is told, and a socket that reconnects may be again.
                if !state.offered.iter().any(|one| one.download.id == download.id) {
                    state.offered.push(Offered {
                        thread,
                        tab,
                        download,
                        state: Saving::Offered,
                    });
                    if state.offered.len() > MOST_OFFERED {
                        state.offered.remove(0);
                    }
                }
            }
            None => {}
        }
    }

    /// The socket broke or is over: the server offers a picker that is still open again.
    pub(super) fn browser_extras_lost(&mut self) {
        let state = &mut self.browser_extras;
        state.chooser = None;
        state.sign_in = None;
        state.pointer = None;
    }

    /// When the pointer is to fade.
    pub(super) fn browser_extras_due(&self) -> Option<Millis> {
        let pointer = self.browser_extras.pointer.filter(|one| one.active)?;
        Some(pointer.since + POINTER_ACTIVE)
    }

    pub(super) fn fade_browser_pointer(&mut self, now: Millis) {
        if let Some(pointer) = &mut self.browser_extras.pointer
            && now >= pointer.since + POINTER_ACTIVE
        {
            pointer.active = false;
        }
    }

    /// Answers the page's picker with the chosen files; none cancels it.
    pub fn browser_answer_chooser(&mut self, files: Vec<PathBuf>) {
        let Some((_, thread, tab)) = self.browser_watched() else {
            return;
        };
        let Some(chooser) = self.browser_chooser() else {
            return;
        };
        if self.browser_sending() {
            return;
        }
        let id = chooser.id.clone();
        let path = upload_path(thread, tab, &id);
        self.browser_extras.sending = Some(id.clone());
        self.browser_file(Job::Upload { path, files }, move |main, answer| {
            let state = &mut main.browser_extras;
            if state.sending.as_ref() == Some(&id) {
                state.sending = None;
            }
            match answer {
                Ok(_) => {
                    if state.chooser.as_ref().is_some_and(|open| open.id == id) {
                        state.chooser = None;
                    }
                }
                // The picker stays, to try again.
                Err(refusal) => main.notice = Some(not_sent(&refusal)),
            }
        });
    }

    /// Signs in with what was typed, or dismisses the question.
    pub fn answer_browser_sign_in(&mut self, accept: bool) {
        let Some(asked) = self.browser_sign_in() else {
            return;
        };
        let username = asked.username.text.to_string();
        let password = asked.password.text.to_string();
        let message = browser_extras::answer_sign_in(
            &asked.challenge,
            accept.then_some((username.as_str(), password.as_str())),
        );
        if self.tell_browser_raw(message)
            && let Some(asked) = &mut self.browser_extras.sign_in
        {
            asked.password = secret();
        }
    }

    /// Saves an offered download into `folder`.
    pub fn save_browser_download(&mut self, id: &str, folder: &Path) {
        let Some(offered) = self
            .browser_extras
            .offered
            .iter_mut()
            .find(|one| one.download.id == id)
        else {
            return;
        };
        if matches!(offered.state, Saving::Saving | Saving::Saved(_)) {
            return;
        }
        offered.state = Saving::Saving;
        let job = Job::Download {
            path: download_path(&offered.thread, &offered.tab, id),
            folder: folder.to_owned(),
            name: offered.download.name.clone(),
        };
        let id = id.to_owned();
        self.browser_file(job, move |main, answer| {
            let offered = main.browser_extras.offered.iter_mut();
            let Some(offered) = offered.into_iter().find(|one| one.download.id == id) else {
                return;
            };
            offered.state = match answer {
                Ok(saved) => Saving::Saved(saved["path"].as_str().unwrap_or_default().into()),
                Err(refusal) => Saving::Failed(refusal.text),
            };
        });
    }

    pub fn dismiss_browser_download(&mut self, id: &str) {
        self.browser_extras
            .offered
            .retain(|one| one.download.id != id);
    }
}

fn not_sent(refusal: &Refusal) -> String {
    format!("Could not send the files to the page. {}", refusal.text)
}
