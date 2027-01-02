//! Whether there is a newer release of this program. The web app's desktop shell looks a moment
//! after its start and then once an hour, and tries a failed look once more
//! (`DesktopUpdates.ts`); so does this, but every ten minutes. What comes of it is [`super::updater`]'s where this copy
//! can be replaced by the app; else it is only told.

use rune::{Latest, Tx, WakeKey, Waker};
use talia_native_client::releases::{self, LookError, Newer, Wait};
use talia_native_client::time::Millis;

use super::App;
use super::notices::Notice;

pub(crate) const WAKE: WakeKey = WakeKey::new(96);
pub(crate) const FIRST: Millis = 15_000;
/// GitHub answers 60 requests an hour without a sign-in, to all behind one address together. One
/// that is answered with "not changed" counts as well, so no `ETag` is sent.
const AGAIN: Millis = 10 * 60 * 1_000;
/// Those 60 are counted anew each hour: a clock that is wrong makes it no longer.
const COUNTED: Millis = 60 * 60 * 1_000;
const LONGEST: Millis = 24 * 60 * 60 * 1_000;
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
    /// A look has not answered yet.
    asked: bool,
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
            asked: false,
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

    /// A look is under way, also one that nobody asked for.
    #[must_use]
    pub fn asked(&self) -> bool {
        self.asked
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

    /// When to look, if the time for it has come: `later` than now.
    pub fn put_overdue(&mut self, now: Millis, later: Millis) -> Option<Millis> {
        self.due.filter(|due| *due <= now)?;
        self.due = Some(now + later);
        self.due
    }

    fn ask(&mut self) {
        let (Some(this), Some(download)) = (&self.this, self.download) else {
            return;
        };
        let asked = (self.list.clone(), this.clone());
        self.asked = true;
        self.answer.request(asked, move |(list, this)| {
            releases::look(&list, &this, download)
        });
    }
}

/// When to look again after GitHub refused because there were too many requests.
fn after(wait: Wait, now: Millis) -> Millis {
    let wait = match wait {
        Wait::For(seconds) => seconds.saturating_mul(1_000).min(LONGEST),
        Wait::Until(second) => { second.saturating_mul(1_000) }
            .saturating_sub(now)
            .min(COUNTED),
        Wait::Unsaid => AGAIN,
    };
    now + wait.max(AGAIN)
}

impl App {
    /// Takes what was answered and asks when it is time. Answers when to be woken next, and
    /// whether there is something new to draw.
    pub fn releases_tick(&mut self, now: Millis) -> (Option<Millis>, bool) {
        let mut changed = false;
        if let Some(answer) = self.releases.answer.take() {
            let before = self.shown_of_releases();
            let state = &mut self.releases;
            state.asked = false;
            let pressed = std::mem::take(&mut state.checking);
            if let Err(LookError::TooMany(wait)) = answer {
                state.due = Some(after(wait, now));
                state.retried = false;
            }
            // Nothing went wrong that a person could do something about.
            let is_put_off = !pressed && matches!(answer, Err(LookError::TooMany(_)));
            match answer {
                Err(_) if is_put_off => {
                    state.failed = None;
                    self.updater.look_put_off();
                }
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
            if !is_put_off {
                self.update_looked();
            }
            changed = pressed || self.shown_of_releases() != before;
        }
        let is_on_a_run = self.is_on_a_run();
        let state = &mut self.releases;
        // The trial of the update makes its versions itself. A release of GitHub's would be later than
        // they are, and be fetched in their place.
        let is_trial = super::trial::updates();
        if state.this.is_none() || state.download.is_none() || is_trial {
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
                self.updater.look_started(false);
            }
            state.due = Some(now + AGAIN);
        }
        (state.due, changed)
    }

    /// The computer woke up, or the window is seen again: a look that is over its time is done now,
    /// or `later`, when the network is there again.
    pub(crate) fn look_if_due(&mut self, later: Millis, tx: &mut Tx) {
        if let Some(due) = self.releases.put_overdue(self.time(), later) {
            tx.wake_at_unix_key(WAKE, due);
        }
    }

    /// What a look can change on the screen.
    fn shown_of_releases(&self) -> impl PartialEq + use<> {
        let state = &self.releases;
        let update = self.updater.update().cloned();
        let found = (state.newer.clone(), state.current, state.failed.clone());
        (found, update)
    }

    /// The user asks now.
    pub fn check_releases(&mut self) {
        if self.is_on_a_run() || self.updater.is_busy() {
            return;
        }
        self.updater.look_started(true);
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
