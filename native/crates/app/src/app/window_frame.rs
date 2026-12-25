//! The window itself: where it was, how large it draws, and holding ⌘Q to quit. The rules are in
//! the client's `window_frame.rs`; this puts them to the window.

use rune::{KeyEvent, QuitKeyEvent, QuitKeyResponse, QuitResponse, Tx, WakeKey, WindowPlacement};
use talia_native_client::Store;
use talia_native_client::time::Millis;
use talia_native_client::window_frame::{Confirm, Did, Frame, Hint, Kept, Quit, Zoom};

use super::App;

/// The wake-ups: to write the window's place, and for what a held quit comes to.
const KEEP: WakeKey = WakeKey::new(42);
const QUIT: WakeKey = WakeKey::new(43);
/// A window that is dragged says where it is many times a second: it is written this long after.
const SETTLED: Millis = 500;

pub struct State {
    kept: Kept,
    /// When what changed is to be written.
    write: Option<Millis>,
    quit: Quit,
}

impl State {
    #[must_use]
    pub fn new(store: &Store) -> Self {
        Self {
            kept: store.window(),
            write: None,
            quit: Quit::default(),
        }
    }

    /// What one point of the app is drawn as.
    #[must_use]
    pub fn zoom(&self) -> f32 {
        self.kept.zoom.factor()
    }

    /// What is said of a quit that is not confirmed yet.
    #[must_use]
    pub fn quit_hint(&self) -> Option<Hint> {
        self.quit.hint()
    }

    #[must_use]
    pub(super) fn is_full_screen(&self) -> bool {
        self.kept.frame.is_some_and(|frame| frame.full_screen)
    }

    /// A press that was waiting for its second, or for the keys to be let go, comes to nothing.
    pub(super) fn forget_quit(&mut self) {
        self.quit = Quit::default();
    }

    /// How ⌘Q is confirmed.
    #[must_use]
    pub fn confirm_quit(&self) -> Confirm {
        self.kept.confirm
    }
}

/// The window's place as the system takes it.
#[must_use]
pub fn placement(frame: Frame) -> WindowPlacement {
    WindowPlacement {
        position: frame.position,
        content_position: frame.position,
        content_size: frame.size,
        scale: frame.scale,
        maximized: frame.maximized,
        full_screen: frame.full_screen,
        ..WindowPlacement::default()
    }
}

fn frame(placement: WindowPlacement) -> Frame {
    // Windows says where a maximized window goes back to.
    let (position, size) = placement
        .restore
        .unwrap_or((placement.position, placement.content_size));
    Frame {
        position,
        size,
        scale: placement.scale,
        maximized: placement.maximized,
        full_screen: placement.full_screen,
    }
}

/// The window moved, or changed its size or its state.
pub fn placed(app: &mut App, placement: WindowPlacement, tx: &mut Tx) -> bool {
    if placement.minimized {
        return false;
    }
    let before = app.window_frame.kept.frame;
    let now = Frame::moved(before, frame(placement));
    if before != Some(now) {
        let due = (app.clock)() + SETTLED;
        app.window_frame.kept.frame = Some(now);
        app.window_frame.write = Some(due);
        tx.wake_at_unix_key(KEEP, due);
    }
    false
}

/// The app goes: what has not been written yet is.
pub fn quitting(app: &mut App, _: &mut Tx) {
    if app.window_frame.write.is_some() {
        app.keep_window();
    }
}

/// ⌘Q and the keys that follow it, before the menu hears of them. "Quit" in a menu stays immediate.
pub fn quit_key(app: &mut App, event: QuitKeyEvent, tx: &mut Tx) -> QuitKeyResponse {
    // Without a window there is nothing to say "hold" in, and upstream too asks only there.
    if app.is_window_closed() {
        return QuitKeyResponse::PassThrough;
    }
    let now = (app.clock)();
    let confirm = app.window_frame.kept.confirm;
    let quit = &mut app.window_frame.quit;
    let did = match event {
        QuitKeyEvent::Pressed => quit.pressed(confirm, now),
        QuitKeyEvent::Released | QuitKeyEvent::Cancelled => quit.released(now),
    };
    follow(app, did, tx);
    match did {
        Did::Pass => QuitKeyResponse::PassThrough,
        Did::Stay | Did::Quit => QuitKeyResponse::Consume,
    }
}

fn follow(app: &mut App, did: Did, tx: &mut Tx) {
    // `Tx::quit` asks nobody, so the files with something unsaved are asked about here.
    if did == Did::Quit && super::quit_requested(app, tx) == QuitResponse::Quit {
        app.keep_window();
        tx.quit();
    }
    if let Some(due) = app.window_frame.quit.due() {
        tx.wake_at_unix_key(QUIT, due);
    }
}

/// Run with every poll. True when there is something new to draw.
pub(super) fn tick(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    if let Some(due) = app.window_frame.write {
        if due <= now {
            app.keep_window();
        } else {
            tx.wake_at_unix_key(KEEP, due);
        }
    }
    let before = app.window_frame.quit.hint();
    let did = app.window_frame.quit.tick(now);
    follow(app, did, tx);
    before != app.window_frame.quit.hint()
}

/// ⌘+, ⌘− and ⌘0.
pub fn key(app: &mut App, event: &KeyEvent) -> bool {
    if !event.mods.cmd || event.mods.alt {
        return false;
    }
    match crate::keys::letter(event) {
        Some('=' | '+') => app.zoom_in(),
        Some('-') => app.zoom_out(),
        Some('0') => app.zoom_reset(),
        _ => return false,
    }
    true
}

impl App {
    pub fn zoom_in(&mut self) {
        self.set_zoom(self.window_frame.kept.zoom.larger());
    }

    pub fn zoom_out(&mut self) {
        self.set_zoom(self.window_frame.kept.zoom.smaller());
    }

    pub fn zoom_reset(&mut self) {
        self.set_zoom(Zoom::default());
    }

    pub fn set_confirm_quit(&mut self, confirm: Confirm) {
        if self.window_frame.kept.confirm != confirm {
            self.window_frame.kept.confirm = confirm;
            // A press that was waiting for its second is forgotten with the old way.
            self.window_frame.forget_quit();
            self.keep_window();
        }
    }

    fn set_zoom(&mut self, zoom: Zoom) {
        if self.window_frame.kept.zoom != zoom {
            self.window_frame.kept.zoom = zoom;
            self.keep_window();
        }
    }

    fn keep_window(&mut self) {
        self.window_frame.write = None;
        // Without the file the window opens as a new one does, which is no reason to say anything.
        let _ = self.store.keep_window(self.window_frame.kept);
    }
}
