//! "Take snapshot": a picture of another window for the message being written
//! (`SnapShotCoordinator`). The way of taking it is the system's ([`client::snapshot`]).
//!
//! [`client::snapshot`]: talia_native_client::snapshot

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::privacy::{self, Permission};
use talia_native_client::client::Action;
use talia_native_client::snapshot::{self, Ask, Desktop};

use super::snapshot_settings::{self, Choices};

use super::{App, Main, Notice};

const FAILED: &str = "Snapshot failed";

const NO_TEXT: &str = "Allow Accessibility in System Settings to include the app's text.";

const LATE: &str = "A snapshot arrived after you pressed send. Look at it, then send again.";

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
            rune_notify::bring_to_front();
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
    /// False when nothing was asked for.
    fn take_snapshot(
        &mut self,
        desktop: Arc<dyn Desktop>,
        captured_at: String,
        running: Arc<AtomicBool>,
        choices: &Choices,
    ) -> bool {
        if desktop.needs_screen_recording()
            && !privacy::status(Permission::ScreenRecording).is_granted()
        {
            // The system asks once; after that only its settings change the answer.
            privacy::request(Permission::ScreenRecording, |_| {});
            let why = match privacy::open_privacy_settings(Permission::ScreenRecording) {
                Ok(()) => "Allow Screen Recording in System Settings, then restart talia.",
                Err(_) => "Allow talia to record the screen in System Settings, then restart it.",
            };
            self.notify(Notice::error(FAILED).text(why));
            return false;
        }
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
        let may = wanted && privacy::status(Permission::Accessibility).is_granted();
        let unread = wanted && !may;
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
            main.snapshot_taken(&thread, unread, answer);
        });
        true
    }

    fn snapshot_taken(
        &mut self,
        thread: &str,
        unread: bool,
        answer: Result<serde_json::Value, talia_native_client::Refusal>,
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
        rune_notify::bring_to_front();
        match failed {
            Ok(shot) => {
                // A message sent off before it came does not take it along unseen.
                self.take_back_held(thread, LATE);
                let took = self.take_picture(thread, &shot.name, shot.png, Some(shot.source));
                // The draft is behind Settings, where nothing of it shows.
                if took && self.settings_page().is_some() {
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
