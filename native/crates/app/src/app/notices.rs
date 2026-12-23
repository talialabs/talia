//! Messages over the window wherever the user is, as the web app's toasts: the state, and what
//! changes it. They are drawn over everything, also over Settings and its dialogs.
//!
//! ```ignore
//! main.notify(Notice::error("Failed to rename thread").text(refusal.text));
//! main.notify(Notice::success("Thread archived").action("Undo", move |main| main.unarchive(&id)));
//! let id = main.notify(Notice::loading("Cloning…"));
//! main.replace_notice(id, Notice::success("Cloned"));
//! main.dismiss_notice(id);
//! ```
//!
//! - `error`, `warning`, `success`, `info`, `loading(title)`; `.text(words)` below the title.
//! - `.action(label, |main|)` or `.action_tx(label, |main, tx|)`: a button, which also closes the
//!   message. `.keeping(label, |main, number|)`: a button that leaves it, any number of them.
//! - A message goes after five seconds (`loading` stays). `.lasting(millis)` and `.stays()` say
//!   otherwise. Its time does not run while the pointer or the keyboard is on the messages or the
//!   window is left.
//! - Escape closes the message the keyboard is on. [`Main::focus_notices`] takes it there.
//! - An error can be copied (its text, or its title without one) unless `.no_copy()`.
//! - `.in_thread(id)`: shown only while that thread is what the window shows; without it, a
//!   message is there whatever thread or page is open. Nothing but its time, its close button, its
//!   button or [`Main::dismiss_notice`] takes a message away.
//!
//! What the message field itself says (a send that failed) stays [`Main::notice`].

mod spoken;

use std::rc::Rc;

use rune::{Tx, WakeKey};
pub use talia_native_client::notices::Kind;
use talia_native_client::notices::{Hold, Stack};
use talia_native_client::time::Millis;

use super::{App, Main};
use crate::notices_view::NOTICES;

/// The wake-up that takes a message away.
const WAKE: WakeKey = WakeKey::new(40);
/// How long the copy button says that it copied.
const COPIED: Millis = 2_000;

type Run = Box<dyn FnOnce(&mut Main, &mut Tx)>;
/// A button that leaves its message where it is; it hears the message's number.
type Kept = Rc<dyn Fn(&mut Main, u64)>;

/// A message to show.
pub struct Notice {
    pub(crate) kind: Kind,
    pub(crate) title: String,
    pub(crate) text: Option<String>,
    pub(crate) button: Option<(String, Option<Run>)>,
    pub(crate) kept: Vec<(String, Kept)>,
    pub(crate) thread: Option<String>,
    lasting: Option<Millis>,
    pub(crate) copy: bool,
    /// All of a long text is shown.
    pub(crate) open: bool,
}

impl Notice {
    fn new(kind: Kind, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            text: None,
            button: None,
            kept: Vec::new(),
            thread: None,
            lasting: kind.lasting(),
            copy: kind == Kind::Error,
            open: false,
        }
    }

    #[must_use]
    pub fn error(title: impl Into<String>) -> Self {
        Self::new(Kind::Error, title)
    }

    #[must_use]
    pub fn warning(title: impl Into<String>) -> Self {
        Self::new(Kind::Warning, title)
    }

    #[must_use]
    pub fn success(title: impl Into<String>) -> Self {
        Self::new(Kind::Success, title)
    }

    #[must_use]
    pub fn info(title: impl Into<String>) -> Self {
        Self::new(Kind::Info, title)
    }

    #[must_use]
    pub fn loading(title: impl Into<String>) -> Self {
        Self::new(Kind::Loading, title)
    }

    #[must_use]
    pub fn text(mut self, words: impl Into<String>) -> Self {
        self.text = Some(words.into());
        self
    }

    #[must_use]
    pub fn action(self, label: &str, run: impl FnOnce(&mut Main) + 'static) -> Self {
        self.action_tx(label, move |main, _| run(main))
    }

    #[must_use]
    pub fn action_tx(
        mut self,
        label: &str,
        run: impl FnOnce(&mut Main, &mut Tx) + 'static,
    ) -> Self {
        self.button = Some((label.to_owned(), Some(Box::new(run))));
        self
    }

    /// Another button, which does not close the message. `run` hears the message's number.
    #[must_use]
    pub fn keeping(mut self, label: &str, run: impl Fn(&mut Main, u64) + 'static) -> Self {
        self.kept.push((label.to_owned(), Rc::new(run)));
        self
    }

    #[must_use]
    pub fn in_thread(mut self, thread: impl Into<String>) -> Self {
        self.thread = Some(thread.into());
        self
    }

    #[must_use]
    pub fn lasting(mut self, millis: Millis) -> Self {
        self.lasting = Some(millis);
        self
    }

    #[must_use]
    pub fn stays(mut self) -> Self {
        self.lasting = None;
        self
    }

    #[must_use]
    pub fn no_copy(mut self) -> Self {
        self.copy = false;
        self
    }

    /// Says which server it is of, for one that is shown on another one's screen.
    pub(super) fn said_of(mut self, server: &str) -> Self {
        self.text = Some(match self.text {
            Some(text) => format!("{server}: {text}"),
            None => server.to_owned(),
        });
        self
    }

    /// What the copy button puts on the clipboard.
    pub(crate) fn copied_words(&self) -> &str {
        self.text.as_deref().unwrap_or(&self.title)
    }
}

#[derive(Default)]
pub struct State {
    spoken: spoken::Spoken,
    pub(crate) stack: Stack<Notice>,
    /// Which one was copied, and until when its button says so.
    copied: Option<(u64, Option<Millis>)>,
}

impl State {
    pub(crate) fn is_copied(&self, id: u64) -> bool {
        self.copied.is_some_and(|(of, _)| of == id)
    }
}

impl Main {
    /// Shows a message; its number takes it back.
    pub fn notify(&mut self, notice: Notice) -> u64 {
        let lasting = notice.lasting;
        self.notices.stack.push(notice, lasting)
    }

    /// Another message in the place of the one numbered `id`, with its whole time: "Cloning…"
    /// becomes "Cloned".
    pub fn replace_notice(&mut self, id: u64, notice: Notice) {
        let lasting = notice.lasting;
        self.notices.stack.replace(id, notice, lasting);
    }

    /// What the messages say, the newest first: for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn notices_said(&self) -> Vec<(Kind, String, Option<String>)> {
        { self.notices.stack.entries().iter() }
            .map(|entry| {
                let notice = &entry.item;
                (notice.kind, notice.title.clone(), notice.text.clone())
            })
            .collect()
    }

    /// Takes the messages that are only words, the oldest first: not one with a button, which
    /// acts on this screen, nor one of a thread, nor one that is still to be replaced.
    pub(super) fn take_plain_notices(&mut self) -> Vec<Notice> {
        let plain: Vec<u64> = { self.notices.stack.entries().iter().rev() }
            .filter(|entry| {
                let notice = &entry.item;
                let waits = notice.kind == Kind::Loading;
                notice.button.is_none() && notice.thread.is_none() && !waits
            })
            .map(|entry| entry.id)
            .collect();
        { plain.into_iter() }
            .filter_map(|id| self.notices.stack.remove(id))
            .collect()
    }

    pub fn dismiss_notice(&mut self, id: u64) {
        self.notices.stack.remove(id);
    }

    /// The button of a message was pressed.
    pub(crate) fn press_notice(&mut self, id: u64, tx: &mut Tx) {
        let run = self
            .notices
            .stack
            .remove(id)
            .and_then(|notice| notice.button);
        if let Some((_, Some(run))) = run {
            run(self, tx);
        }
    }

    /// A button that keeps its message was pressed.
    pub(crate) fn press_kept(&mut self, id: u64, at: usize) {
        let notice = self.notices.stack.get_mut(id);
        let run = notice.and_then(|notice| notice.kept.get(at));
        if let Some(run) = run.map(|(_, run)| Rc::clone(run)) {
            run(self, id);
        }
    }

    /// Other words below the title of a message that is shown.
    pub(crate) fn say_notice(&mut self, id: u64, words: &str) {
        if let Some(notice) = self.notices.stack.get_mut(id) {
            notice.text = Some(words.to_owned());
        }
    }

    /// The errors and staying warnings of the screen this one takes the place of, which nobody
    /// may have read. Their
    /// buttons stay with it: what they would act on is not here.
    pub(super) fn take_over_errors(&mut self, old: &mut State) {
        let errors = old.stack.entries().iter().rev();
        let errors = errors.filter(|entry| {
            let stays = entry.item.kind == Kind::Warning && entry.item.lasting.is_none();
            entry.item.kind == Kind::Error || stays
        });
        let errors: Vec<u64> = errors.map(|entry| entry.id).collect();
        for id in errors {
            if let Some(mut notice) = old.stack.remove(id) {
                notice.button = None;
                notice.kept.clear();
                self.notify(notice);
            }
        }
    }

    pub(crate) fn open_notice(&mut self, id: u64) {
        if let Some(notice) = self.notices.stack.get_mut(id) {
            notice.open = !notice.open;
        }
    }

    pub(crate) fn copy_notice(&mut self, id: u64, tx: &mut Tx) {
        if let Some(notice) = self.notices.stack.get_mut(id) {
            tx.copy(notice.copied_words().to_owned());
            self.notices.copied = Some((id, None));
        }
    }

    /// Takes the keyboard to the messages; false when none is shown.
    pub fn focus_notices(&mut self, tx: &mut Tx) -> bool {
        let shown = self.any_notice_shown();
        if shown {
            tx.focus_next_in(NOTICES, true);
        }
        shown
    }

    fn any_notice_shown(&self) -> bool {
        { self.notices.stack.entries().iter() }.any(|entry| self.shows_notice(&entry.item))
    }

    pub(crate) fn hold_notices(&mut self, hold: Hold, on: bool, now: Millis) {
        self.notices.stack.hold(hold, on, now);
    }

    /// The window has the keyboard, or lost it.
    pub(crate) fn notices_focus(&mut self, focused: bool, now: Millis) {
        self.hold_notices(Hold::Away, !focused, now);
    }

    /// Whether a message of `thread` can be seen: no thread is, behind a page or Settings.
    pub(crate) fn shows_notice(&self, notice: &Notice) -> bool {
        notice.thread.as_deref().is_none_or(|thread| {
            self.settings_page().is_none()
                && self.page().is_none()
                && self.pane_of(thread).is_some()
        })
    }

    fn tick_notices(&mut self, now: Millis) -> bool {
        // What is no longer drawn does not say that the pointer or the keyboard left it.
        if !self.any_notice_shown() {
            self.hold_notices(Hold::Pointer, false, now);
            self.hold_notices(Hold::Keyboard, false, now);
        }
        let shown: Vec<_> = self.of_panes(|main| main.thread_id().map(str::to_owned));
        let covered = self.settings_page().is_some() || self.page().is_some();
        let gone = self.notices.stack.tick(now, |notice| {
            { notice.thread.as_deref() }.is_none_or(|of| {
                !covered && shown.iter().any(|thread| thread.as_deref() == Some(of))
            })
        });
        let said = match &mut self.notices.copied {
            Some((_, until @ None)) => {
                *until = Some(now + COPIED);
                false
            }
            Some((_, Some(until))) if *until <= now => {
                self.notices.copied = None;
                true
            }
            _ => false,
        };
        gone || said
    }

    fn notices_due(&self) -> Option<Millis> {
        let copied = self.notices.copied.and_then(|(_, until)| until);
        [self.notices.stack.next_due(), copied]
            .into_iter()
            .flatten()
            .min()
    }
}

/// Takes away what is over, and asks to be woken for the next. True when there is something new to
/// draw.
pub(super) fn poll(app: &mut App, now: Millis, tx: &mut Tx) -> bool {
    spoken::poll(app, now, tx);
    app.bring_notices();
    let Some(main) = app.main_mut() else {
        return false;
    };
    let changed = main.tick_notices(now);
    if let Some(due) = main.notices_due() {
        tx.wake_at_unix_key(WAKE, due);
    }
    changed
}
