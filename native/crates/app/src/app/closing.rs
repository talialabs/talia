//! A Mac's app goes on when its window is closed, as upstream's does (`DesktopLifecycle.ts`:
//! `window-all-closed` quits everywhere else, `activate` brings the window back). The window is only
//! put away: everything in it stays as it stands, so nothing is asked and nothing typed is sent.
//! What must not go on without a window ends here. Everywhere else the app ends with its window.

use rune::{CloseResponse, Tx, WakeKey};
use talia_native_client::time::Millis;

use super::{App, Main, Parting};

const FULL_SCREEN_LEFT: WakeKey = WakeKey::new(272);
/// macOS leaves full screen in under a second. A window that is put away before leaves its black
/// screen behind.
const LEAVES_FULL_SCREEN: Millis = 1_200;

#[derive(Default)]
pub struct State {
    /// Brings the window back. None where the app ends with its window.
    open: Option<Box<dyn Fn() + Send>>,
    closed: bool,
    /// Something is to be seen in the window, which is closed.
    asks: bool,
    /// When a window that was closed in full screen is put away.
    due: Option<Millis>,
}

impl App {
    /// From now on the app goes on without its window; `open` brings that back.
    pub fn outlives_window(&mut self, open: impl Fn() + Send + 'static) {
        self.closing.open = Some(Box::new(open));
    }

    /// The window is closed and the app goes on.
    #[must_use]
    pub fn is_window_closed(&self) -> bool {
        self.closing.closed
    }

    /// The window is closed, or will be once it has left full screen.
    pub(crate) fn is_window_going(&self) -> bool {
        self.closing.closed || self.closing.due.is_some()
    }

    /// The window in front of everything, also one that is closed, hidden or minimised.
    pub(crate) fn come_forward(&mut self, tx: &mut Tx) {
        tx.unhide_app();
        self.closing.due = None;
        if self.closing.closed {
            self.window_is_back();
            if let Some(open) = &self.closing.open {
                open();
            }
        } else {
            tx.focus_window("main");
        }
    }

    /// The same where there is no [`Tx`]: a closed window comes with the next poll.
    pub(super) fn raise(&mut self) {
        if self.closing.closed {
            self.closing.asks = true;
        } else {
            rune_notify::bring_to_front();
        }
    }

    /// The window shows again, whatever brought it back.
    pub(crate) fn window_is_back(&mut self) {
        if !std::mem::take(&mut self.closing.closed) {
            return;
        }
        self.tell_closed(false);
        // It comes back in front. Rune says so only if it had heard that the window lost the keyboard.
        self.window_focus(true);
    }

    /// Where the app outlives its window, what a press on the red button comes to.
    pub(super) fn put_away(&mut self, tx: &mut Tx) -> Option<CloseResponse> {
        self.closing.open.as_ref()?;
        // A second press while it leaves full screen, which the system calls left from the start.
        if self.closing.due.is_some() {
            return Some(CloseResponse::Defer);
        }
        if !self.window_frame.is_full_screen() {
            return Some(CloseResponse::Close);
        }
        tx.set_full_screen(false);
        let due = self.time() + LEAVES_FULL_SCREEN;
        self.closing.due = Some(due);
        tx.wake_at_unix_key(FULL_SCREEN_LEFT, due);
        Some(CloseResponse::Defer)
    }

    fn tell_closed(&mut self, closed: bool) {
        self.tell_hidden();
        for id in self.all_servers() {
            if let Some(main) = self.server_mut(&id) {
                main.threads.closed = closed;
                if closed {
                    main.goes_unseen();
                } else {
                    main.tend_own_pages();
                }
            }
        }
    }
}

impl Main {
    /// Nothing plays that nobody can stop, and what is kept on the disk by itself is there now.
    fn goes_unseen(&mut self) {
        self.stop_reading();
        self.stop_recording_player(None);
        self.pause_players(false);
        self.write_all_files();
        self.flush_unsent();
        self.keep_pull_talk();
    }

    /// Brings the app to the front. A closed window is opened by the app ([`tick`]): the system would
    /// show it without anything drawn in it.
    pub(super) fn raise(&mut self) {
        if self.threads.closed {
            self.threads.asks_window = true;
        } else {
            rune_notify::bring_to_front();
        }
    }
}

/// The window has closed. With an app that quits it closes too, after everything was written.
pub fn closed(app: &mut App, tx: &mut Tx) {
    if app.closing.open.is_none() || app.closing.closed || rune::quitting() {
        return;
    }
    super::window_frame::quitting(app, tx);
    app.window_frame.forget_quit();
    // A question that stood in the window is answered with "not now".
    if app.parting() == Some(Parting::Quit) {
        app.answer_parting(false, tx);
    }
    if app.quit_question().is_some() {
        app.stay(tx);
    }
    app.closing.closed = true;
    app.closing.due = None;
    app.window_focus(false);
    // As when the screen is locked: what was said goes into its message.
    app.close_microphones();
    app.each_on_window(|app| {
        app.end_recordings();
        false
    });
    app.tell_closed(true);
    app.follow_ahead(app.time(), tx);
}

/// Run with every poll.
pub(super) fn tick(app: &mut App, now: Millis, tx: &mut Tx) {
    if let Some(due) = app.closing.due {
        if now < due {
            tx.wake_at_unix_key(FULL_SCREEN_LEFT, due);
        } else {
            app.closing.due = None;
            // Else the person has gone back into it.
            if !app.window_frame.is_full_screen() {
                tx.close_window();
            }
        }
    }
    let mut asked = std::mem::take(&mut app.closing.asks);
    for id in app.all_servers() {
        if let Some(main) = app.server_mut(&id) {
            asked |= std::mem::take(&mut main.threads.asks_window);
        }
    }
    if asked {
        app.come_forward(tx);
    }
}
