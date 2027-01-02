//! What `scripts/mac-run` asks of the built app through `TALIA_APP_TRIAL`, on a machine where
//! nobody can click or look: that it says on stderr what the server has answered, and with
//! `new-thread` that it goes on to the new-thread page. Without the variable nothing happens.
//!
//! `media-rests` opens the thread with a video and a sound and says when both are open,
//! `media-video` plays the one again and again, `media-sound` first the one and then the other.
//!
//! `web-page` opens an HTML file of that thread's project in the side panel and says when the web
//! engine has it. `mcp-app` opens the thread with an app of an MCP server and says when the app has
//! heard its host, called its tool and asked for its height.
//!
//! `browser-tab` opens the address in `TALIA_APP_TRIAL_TAB` in a browser's tab beside that thread
//! and says where its tabs are and what they ask, whenever that changed. `agents-tab` says the same
//! beside the thread whose agent works in such a tab. `own-tab` opens the address once the server on this
//! computer takes this app for the one that draws its tabs.
//!
//! In a build for the trial of the update ([`TRIAL`]) `update` presses the arrow once a version is
//! ready, and GitHub is not asked for releases. In every other build it does nothing.

use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use talia_native_client::updater::signature::TRIAL;

use crate::app::players::Face;

use super::Main;
use super::right::Surface;

/// The variable, read once a view has arrived.
const NAME: &str = "TALIA_APP_TRIAL";
/// Its value that opens an HTML file.
const PAGE: &str = "web-page";
/// Its value that opens the thread with an app.
const BOARD: &str = "mcp-app";
/// Its value that opens a browser's tab.
const TAB: &str = "browser-tab";
/// Its value that opens the thread of the agent that works in a tab.
const AGENTS: &str = "agents-tab";
/// Its value that opens a tab of the server's.
const OWN: &str = "own-tab";
/// The address for a tab.
const ADDRESS: &str = "TALIA_APP_TRIAL_TAB";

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
            if trial.starts_with("media-") || [PAGE, TAB, OWN].contains(&trial.as_str()) {
                self.open_thread("media");
            }
            if trial == BOARD {
                self.open_thread("board");
            }
            if trial == AGENTS {
                self.open_thread("buoys");
            }
            if trial == "new-thread" {
                self.new_thread();
                eprintln!("talia: on the new-thread page");
            }
        }
        if !was_there && self.thread().is_some() {
            eprintln!("talia: a thread is open");
            if trial == PAGE {
                self.open_surface(Surface::File("media/page/index.html".to_owned()));
            }
            if trial == TAB {
                self.new_browser_tab(std::env::var(ADDRESS).ok());
            }
        }
    }

    /// Whenever the page of a file was looked at.
    pub(super) fn trial_of_page(&mut self) {
        static SAID: OnceLock<()> = OnceLock::new();
        if SAID.get().is_none()
            && std::env::var(NAME).is_ok_and(|trial| trial == PAGE)
            && self.file_web().is_some_and(|web| web.tend() == Ok(true))
            && SAID.set(()).is_ok()
        {
            eprintln!("talia: the web engine has the page");
        }
    }

    /// Whenever the browser's tabs were looked at.
    pub(super) fn trial_of_tab(&mut self) {
        static SAID: Mutex<String> = Mutex::new(String::new());
        static OPENED: OnceLock<()> = OnceLock::new();
        let Some(trial) = { std::env::var(NAME).ok() }
            .filter(|trial| [TAB, AGENTS, OWN].contains(&trial.as_str()))
        else {
            return;
        };
        if trial == OWN
            && self.thread().is_some()
            && self.draws_for_server()
            && OPENED.set(()).is_ok()
        {
            self.new_browser_tab(std::env::var(ADDRESS).ok());
        }
        let now = self.pages_in_words();
        let mut said = SAID.lock().unwrap_or_else(PoisonError::into_inner);
        if *said != now {
            eprintln!("talia: tabs\n{now}talia: that is all");
            *said = now;
        }
    }

    /// Whenever the apps were looked at.
    pub(super) fn trial_of_app(&mut self) {
        static SAID: OnceLock<()> = OnceLock::new();
        if SAID.get().is_none()
            && std::env::var(NAME).is_ok_and(|trial| trial == BOARD)
            && { self.html.live.all().iter() }.any(|live| live.ready && live.height == 300)
            && SAID.set(()).is_ok()
        {
            eprintln!("talia: the app has done all it can");
        }
    }

    /// What `media-…` does next, whenever the players were looked at. `step` is how far it is.
    pub(super) fn trial_of_media(&mut self) {
        const VIDEO: &str = "media/run.mp4";
        const SOUND: &str = "media/horn.mp3";
        static TRIAL: OnceLock<Option<String>> = OnceLock::new();
        static STEP: AtomicU8 = AtomicU8::new(0);
        let trial = TRIAL.get_or_init(|| std::env::var(NAME).ok());
        let Some(does) = trial.as_deref().and_then(|t| t.strip_prefix("media-")) else {
            return;
        };
        let face = |main: &Self, key| main.seen.player(key).map(|shown| shown.face);
        let (Some(video), Some(sound)) = (face(self, VIDEO), face(self, SOUND)) else {
            return;
        };
        let says = |what: &str, face: &Face| {
            eprintln!(
                "talia: {what} ({:.1} of {:.1} seconds, picture {:?}, {:?})",
                face.at,
                face.length.unwrap_or(0.0),
                face.size,
                face.lost,
            );
        };
        let step = STEP.load(Relaxed);
        let done = match step {
            0 if video.lost.is_some() || sound.lost.is_some() => {
                says("the video is lost", &video);
                says("the sound is lost", &sound);
                9
            }
            0 if video.length.is_some() && sound.length.is_some() => {
                says("the video and the sound are open", &video);
                if does == "rests" {
                    9
                } else {
                    self.press_player(VIDEO);
                    1
                }
            }
            1 if self.player_at(VIDEO) > 2.0 => {
                says("the video plays", &video);
                if does == "sound" {
                    self.press_player(SOUND);
                    3
                } else {
                    self.move_player(VIDEO, 5.0);
                    2
                }
            }
            2 if self.player_at(VIDEO) > 9.0 => {
                says("the video plays on from another place", &video);
                self.move_player(VIDEO, -7.0);
                2
            }
            3 if sound.playing && !video.playing && sound.at > 1.0 => {
                says("the sound plays and the video has stopped", &sound);
                9
            }
            same => same,
        };
        STEP.store(done, Relaxed);
    }
}
