//! "Take snapshot": a picture of another window for the message being written
//! (`SnapShotCoordinator`). The way of taking it is the system's ([`client::snapshot`]).
//!
//! [`client::snapshot`]: talia_native_client::snapshot

use std::sync::Arc;

use rune::privacy::{self, Permission};
use talia_native_client::client::Action;
use talia_native_client::snapshot::{self, Ask, Desktop};

use super::{App, Main, Notice};

const FAILED: &str = "Snapshot failed";

impl App {
    /// Takes a picture for the thread in front; the answer comes when the system has taken it.
    pub fn take_snapshot(&mut self) {
        let (Some(desktop), captured_at) = (self.snapshots.clone(), self.now) else {
            return;
        };
        if let Some(main) = self.main_mut() {
            main.take_snapshot(desktop, talia_native_client::usage::iso(captured_at));
        }
    }
}

impl Main {
    fn take_snapshot(&mut self, desktop: Arc<dyn Desktop>, captured_at: String) {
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
            return;
        }
        // The thread that is in front now gets it, wherever the person is by then.
        if self.thread_id().is_none() {
            self.new_thread_here();
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            self.notify(Notice::error("Snapshot taken, but no project is available"));
            return;
        };
        let ask = Ask {
            folder: std::env::temp_dir(),
            not_process: Some(std::process::id()),
        };
        let action = move |number| Action::SnapShot {
            number,
            desktop,
            ask,
            captured_at,
        };
        self.ask_client(action, move |main, answer| {
            main.snapshot_taken(&thread, answer);
        });
    }

    fn snapshot_taken(
        &mut self,
        thread: &str,
        answer: Result<serde_json::Value, talia_native_client::Refusal>,
    ) {
        match answer {
            Ok(answer) => {
                // The person was at another app, or at the system's chooser.
                rune_notify::bring_to_front();
                match snapshot::picture(&answer) {
                    Some(picture) => self.attach_to(thread, picture),
                    None => {
                        let why = "The picture is too large to attach.";
                        self.notify(Notice::error(FAILED).text(why));
                    }
                }
            }
            Err(refusal) if refusal.tag == "cancelled" => {}
            Err(refusal) => {
                rune_notify::bring_to_front();
                self.notify(Notice::error(FAILED).text(refusal.text));
            }
        }
    }
}
