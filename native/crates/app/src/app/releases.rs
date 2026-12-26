//! Whether there is a newer release of this program. The web app's desktop shell looks a moment
//! after its start and then once an hour, and tries a failed look once more
//! (`DesktopUpdates.ts`); so does this. What comes of it is [`super::updater`]'s where this copy
//! can be replaced by the app; else it is only told.

use rune::{Latest, WakeKey, Waker};
use talia_native_client::releases::{self, LookError, Newer};
use talia_native_client::time::Millis;

use super::App;
use super::notices::Notice;

pub(crate) const WAKE: WakeKey = WakeKey::new(96);
const FIRST: Millis = 15_000;
const AGAIN: Millis = 60 * 60 * 1_000;
const RETRY: Millis = 2 * 60 * 1_000;

/// The version this program was released as. A build from source has none.
#[must_use]
pub fn built_as() -> Option<&'static str> {
    option_env!("TALIA_RELEASE_VERSION").filter(|this| releases::is_version(this))
}

pub struct State {
    /// The version this program was released as. A build from source has none and asks nothing.
    pub this: Option<String>,
    /// The commits of its two halves, when they are different ones.
    pub halves: Option<String>,
    /// Where the releases are listed.
    pub list: String,
    /// The download of this computer. Without one nothing is asked.
    pub download: Option<&'static str>,
    due: Option<Millis>,
    retried: bool,
    answer: Latest<Result<Option<Newer>, LookError>>,
    newer: Option<Newer>,
    /// The newest in a folder on this computer.
    pub(super) in_folder: Option<Newer>,
    dismissed: Option<String>,
    /// The notice at the foot of the sidebar is open.
    pub open: bool,
    /// A press of the user waits for its answer.
    checking: bool,
    /// The last answer was that there is nothing newer.
    current: bool,
    /// Why the last look failed.
    failed: Option<String>,
}

impl State {
    pub(super) fn new(dismissed: Option<String>) -> Self {
        Self {
            this: built_as().map(str::to_owned),
            halves: { built_as() }
                .and_then(|_| std::env::current_exe().ok())
                .and_then(|program| releases::halves(&program)),
            list: releases::LIST.to_owned(),
            download: releases::DOWNLOAD,
            due: None,
            retried: false,
            answer: Latest::default(),
            newer: None,
            in_folder: None,
            dismissed,
            open: false,
            checking: false,
            current: false,
            failed: None,
        }
    }

    /// Takes a release that was found. Scenes and tests give their own.
    pub fn found(&mut self, newer: Newer) {
        self.newer = Some(newer);
        self.dismissed = None;
        self.current = false;
        self.failed = None;
    }

    pub(super) fn set_waker(&self, waker: Waker) {
        // The first look is counted from the first run of `poll`.
        if self.this.is_some() {
            waker();
        }
        self.answer.set_waker(waker);
    }

    /// The newer release, whether or not its notice was put away.
    #[must_use]
    pub fn newer(&self) -> Option<&Newer> {
        match (&self.newer, &self.in_folder) {
            (Some(newer), Some(own)) if releases::is_later(&newer.version, &own.version) => {
                Some(newer)
            }
            (newer, own) => own.as_ref().or(newer.as_ref()),
        }
    }

    /// The release to tell about unasked: a newer one that was not put away.
    #[must_use]
    pub fn told(&self) -> Option<&Newer> {
        let newer = self.newer.as_ref();
        newer.filter(|newer| self.dismissed.as_ref() != Some(&newer.version))
    }

    #[must_use]
    pub fn checking(&self) -> bool {
        self.checking
    }

    #[must_use]
    pub fn current(&self) -> bool {
        self.current
    }

    /// Why the last look failed, until one answers.
    #[must_use]
    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    fn ask(&self) {
        let (Some(this), Some(download)) = (&self.this, self.download) else {
            return;
        };
        let asked = (self.list.clone(), this.clone());
        self.answer.request(asked, move |(list, this)| {
            releases::look(&list, &this, download)
        });
    }
}

impl App {
    /// Takes what was answered and asks when it is time. Answers when to be woken next, and
    /// whether there is something new to draw.
    pub fn releases_tick(&mut self, now: Millis) -> (Option<Millis>, bool) {
        let state = &mut self.releases;
        let mut changed = false;
        if let Some(answer) = state.answer.take() {
            changed = true;
            let pressed = std::mem::take(&mut state.checking);
            match answer {
                Ok(newer) => {
                    state.retried = false;
                    state.current = newer.is_none();
                    state.newer = newer;
                    state.failed = None;
                }
                // What was found before stands.
                Err(error) => {
                    state.current = false;
                    state.failed = Some(error.to_string());
                    if !pressed && !std::mem::replace(&mut state.retried, true) {
                        state.due = Some(now + RETRY);
                    }
                    if let (true, Some(main)) = (pressed, self.main_mut()) {
                        let words = error.to_string();
                        main.notify(Notice::error("Could not check for updates").text(words));
                    }
                }
            }
            self.update_looked();
        }
        let is_on_a_run = self.is_on_a_run();
        let state = &mut self.releases;
        if state.this.is_none() || state.download.is_none() {
            return (None, changed);
        }
        let due = *state.due.get_or_insert(now + FIRST);
        if now >= due {
            if is_on_a_run {
                // Soon after it.
                state.due = Some(now + RETRY);
                return (state.due, changed);
            }
            if !self.updater.is_busy() {
                state.ask();
                self.updater.look_started();
            }
            state.due = Some(now + AGAIN);
        }
        (state.due, changed)
    }

    /// The user asks now.
    pub fn check_releases(&mut self) {
        if self.is_on_a_run() || self.updater.is_busy() {
            return;
        }
        self.updater.look_started();
        self.updater.versions.look_now();
        self.releases.checking = true;
        self.releases.current = false;
        self.releases.ask();
    }

    /// Nothing more is told unasked about this version.
    pub fn dismiss_release(&mut self) {
        let Some(version) = self.releases.told().map(|newer| newer.version.clone()) else {
            return;
        };
        self.releases.open = false;
        let kept = self.store.dismiss_release(&version);
        self.releases.dismissed = Some(version);
        if let (Err(error), Some(main)) = (kept, self.main_mut()) {
            let words = format!("The notice will come back: {error}");
            main.notify(Notice::error("The notice could not be put away").text(words));
        }
    }
}
