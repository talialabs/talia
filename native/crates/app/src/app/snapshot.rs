//! "Take snapshot": a picture of a window for the message being written
//! (`SnapShotCoordinator`). The way of taking it is the system's ([`client::snapshot`]).
//!
//! [`client::snapshot`]: talia_native_client::snapshot

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use rune::Pixels;
use rune::privacy::{self, Permission};
use talia_native_client::client::Action;
use talia_native_client::snapshot::{self, Ask, Desktop};

use super::snapshot_settings::{self, Choices, lacks_text_leave};

use super::{App, Main, Notice, conversation};

const FAILED: &str = "Snapshot failed";

const NO_TEXT: &str = "Allow Accessibility in System Settings to include the app's text.";

const LATE: &str = "A snapshot arrived after you pressed send. Look at it, then send again.";

/// The tile of a snapshot that has just come in moves into its place (`snapShotAnimations`).
#[derive(Default)]
pub(crate) struct Arrives {
    /// When that picture was taken, which tells it from others.
    taken: Option<String>,
    /// The system asks for less motion.
    still: Cell<bool>,
    /// The apps' icons of the tiles, read once, by their data URL.
    icons: RefCell<HashMap<String, Option<Pixels>>>,
}

impl Main {
    /// Whether the tile of the picture this says of is to move in.
    #[must_use]
    pub fn snapshot_arrives(&self, source: &Value) -> bool {
        let arrives = &self.settings.arrives;
        !arrives.still.get()
            && arrives.taken.is_some()
            && arrives.taken.as_deref() == source["capturedAt"].as_str()
    }

    /// The icon a snapshot's source carries, ready to draw.
    pub(crate) fn snapshot_icon(&self, source: &Value) -> Option<Pixels> {
        let url = source["appIconDataUrl"].as_str()?;
        let mut icons = self.settings.arrives.icons.borrow_mut();
        let read = || {
            let png = snapshot::icon_png(source)?;
            let made = conversation::decode(&png, 64, 64)?;
            Some(Pixels::from_rgba(made.size.0, made.size.1, made.rgba))
        };
        icons.entry(url.to_owned()).or_insert_with(read).clone()
    }

    /// What the system says of motion, before anything is drawn.
    pub(crate) fn drawn_still(&self, still: bool) {
        self.settings.arrives.still.set(still);
    }

    /// The system asks for less motion.
    pub(crate) fn moves_nothing(&self) -> bool {
        self.settings.arrives.still.get()
    }

    /// Another thread is shown: its tiles are where they are.
    pub(super) fn arrived(&mut self) {
        self.settings.arrives.taken = None;
    }
}

impl App {
    /// Takes a picture for the thread in front; the answer comes when the system has taken it.
    pub fn take_snapshot(&mut self) {
        let (Some(desktop), captured_at) = (self.snapshots.clone(), self.now) else {
            return;
        };
        let choices = Choices::of(&self.snapshot_device());
        if !choices.enabled {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error(snapshot_settings::NOT_ENABLED));
            }
            return;
        }
        if self.main().is_none() {
            // The first screen has no draft to put it in; it says so.
            self.machines.said = Some("Connect to a server to take a snapshot.".to_owned());
            self.raise();
            return;
        }
        let running = Arc::clone(&self.capturing);
        // One at a time.
        if running.swap(true, Ordering::AcqRel) {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::warning("A snapshot is already being taken."));
            }
            return;
        }
        // Refused before the window is moved or a thread begun.
        if !{ self.main_mut() }.is_some_and(|main| main.may_record(desktop.as_ref())) {
            running.store(false, Ordering::Release);
            return;
        }
        // With no thread in front and no project here to begin one in, it is begun where there is one.
        let empty = self.main().filter(|main| main.thread_id().is_none());
        if let Some((server, project)) = empty.and_then(|main| self.elsewhere(main)) {
            self.go_there(&server, None, |main| main.new_thread_in(&project));
        }
        let asked = self.main_mut().is_some_and(|main| {
            let at = talia_native_client::usage::iso(captured_at);
            main.take_snapshot(desktop, at, Arc::clone(&running), &choices)
        });
        if asked {
            self.snap.play(choices.sound);
        } else {
            running.store(false, Ordering::Release);
        }
    }
}

impl Main {
    /// False, with the reason said, where the system has not let the screen be recorded.
    fn may_record(&mut self, desktop: &dyn Desktop) -> bool {
        if !desktop.needs_screen_recording()
            || privacy::status(Permission::ScreenRecording).is_granted()
        {
            return true;
        }
        // The system asks once; after that only its settings change the answer.
        privacy::request(Permission::ScreenRecording, |_| {});
        let why = match privacy::open_privacy_settings(Permission::ScreenRecording) {
            Ok(()) => "Allow Screen Recording in System Settings, then restart talia.",
            Err(_) => "Allow talia to record the screen in System Settings, then restart it.",
        };
        self.notify(Notice::error(FAILED).text(why));
        false
    }

    /// False when nothing was asked for.
    fn take_snapshot(
        &mut self,
        desktop: Arc<dyn Desktop>,
        captured_at: String,
        running: Arc<AtomicBool>,
        choices: &Choices,
    ) -> bool {
        // The thread that is in front now gets it, wherever the person is by then.
        if self.thread_id().is_none() {
            self.new_thread_here();
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            self.notify(Notice::error(FAILED).text("No project is available for a snapshot."));
            return false;
        };
        // Without the leave the picture goes alone, and that is said.
        let wanted = choices.text && desktop.can_read_text();
        let may = wanted && !lacks_text_leave(desktop.as_ref());
        let unread = wanted && !may;
        let animate = choices.animations;
        let ask = Ask {
            folder: std::env::temp_dir(),
            id: self.new_id("window"),
            running,
            not_process: Some(std::process::id()),
            flash: choices.flash,
            text: may,
        };
        let action = move |number| Action::SnapShot {
            number,
            desktop,
            ask,
            captured_at,
        };
        self.ask_client(action, move |main, answer| {
            main.snapshot_taken(&thread, unread, animate, answer);
        });
        true
    }

    fn snapshot_taken(
        &mut self,
        thread: &str,
        unread: bool,
        animate: bool,
        answer: Result<Value, talia_native_client::Refusal>,
    ) {
        let failed = match answer {
            Ok(answer) => snapshot::shot(&answer).ok_or_else(|| {
                let why = "Could not capture the active window.";
                why.to_owned()
            }),
            Err(refusal) if refusal.tag == "cancelled" => return,
            Err(refusal) => Err(refusal.text),
        };
        // The person was at another app.
        self.raise();
        match failed {
            Ok(shot) => {
                // A message sent off before it came does not take it along unseen.
                self.take_back_held(thread, LATE);
                let taken = shot.source["capturedAt"].as_str().filter(|_| animate);
                self.settings.arrives.taken = taken.map(str::to_owned);
                let took = self.take_picture(thread, &shot.name, shot.png, Some(shot.source));
                // The draft is behind Settings or the usage, where nothing of it shows.
                if took && self.panes_covered() {
                    let added = Notice::success("Snapshot added");
                    self.notify(added.text("It is in the draft of the thread you had open."));
                }
                if took && unread {
                    self.notify(Notice::warning("Only the picture was added").text(NO_TEXT));
                }
            }
            Err(why) => {
                self.notify(Notice::error(FAILED).text(why));
            }
        }
    }
}
