//! Messages over the window wherever the user is, as the web app's toasts: the state, and what
//! changes it. They are drawn over everything, also over Settings. Those that stood there when a
//! dialog opened are put aside until it closes; what comes meanwhile is over the dialog too.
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
//!   otherwise. Its time does not run while the pointer or the keyboard is on the messages, the
//!   window is left, or a dialog has put it aside.
//! - Escape closes the message the keyboard is on. [`Main::focus_notices`] takes it there.
//! - An error can be copied (its text, or its title without one) unless `.no_copy()`.
//! - `.in_thread(id)`: shown only while that thread is what the window shows; without it, a
//!   message is there whatever thread or page is open. Nothing but its time, its close button, its
//!   button or [`Main::dismiss_notice`] takes a message away.
//!
//! What the message field itself says (a send that failed) is [`Main::say`]: it stands there, and
//! where a page or the settings are in front of the field, a message over the window says it.

mod clones;
mod spoken;
mod undo;
mod warnings;

pub(crate) use spoken::behind;
pub(crate) use undo::Undoable;

use std::collections::HashMap;
use std::rc::Rc;

use rune::{LiveRegion, Tx, WakeKey};
use talia_native_client::Refusal;
use talia_native_client::commits::refusal_words;
pub use talia_native_client::notices::Kind;
use talia_native_client::notices::{Hold, Stack};
use talia_native_client::time::Millis;
use talia_native_parts::dialog::Open;

use super::pages::Page;
use super::{App, Main, Wakes};
use crate::notices_view::{NOTICES, PEEK, top, visible};

/// The wake-up that takes a message away.
const WAKE: WakeKey = WakeKey::new(40);
/// How long the place of a message that left still takes a press. The web app's card slides out in
/// 500 ms, and is past the place of its cross after some 220.
const LEAVING: Millis = 250;
/// How long the copy button says that it copied.
const COPIED: Millis = 2_000;

type Run = Box<dyn FnOnce(&mut Main, &mut Tx)>;
/// A button that leaves its message where it is; it hears the message's number.
type Kept = Rc<dyn Fn(&mut Main, u64)>;

#[derive(Default)]
struct Goes {
    action: bool,
    other: bool,
    /// Of [`Notice::keeping`]'s buttons, by their place.
    kept: Vec<usize>,
}

/// A message to show.
pub struct Notice {
    pub(crate) kind: Kind,
    pub(crate) title: String,
    pub(crate) text: Option<String>,
    pub(crate) button: Option<(String, Option<Run>)>,
    /// A second button, before the first.
    pub(crate) other: Option<(String, Option<Run>)>,
    pub(crate) kept: Vec<(String, Kept)>,
    /// Which buttons take the user somewhere, which is of no use on a server out of sight.
    goes: Goes,
    pub(crate) thread: Option<String>,
    lasting: Option<Millis>,
    pub(crate) copy: bool,
    /// It repeats what the message field says, so it is not shown while that line is.
    line: bool,
    /// All of a long text is shown.
    pub(crate) open: bool,
    /// Its words say whose it is.
    named: bool,
    /// Whoever says it says it again on the screen that takes the place of this one.
    again: bool,
    /// It stands under the tools of a page and a device, not over their record button.
    pub(crate) below_tools: bool,
    /// The dialog that came after it, so it is not shown until that closes: the first that is open
    /// over the window is 1, one over that 2. None is 0.
    under: usize,
}

impl Notice {
    fn new(kind: Kind, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            text: None,
            button: None,
            other: None,
            kept: Vec::new(),
            goes: Goes::default(),
            thread: None,
            lasting: kind.lasting(),
            copy: kind == Kind::Error,
            line: false,
            open: false,
            named: false,
            again: false,
            below_tools: false,
            under: 0,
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

    /// A second button (`secondaryActionProps`), before the first.
    #[must_use]
    pub fn other(mut self, label: &str, run: impl FnOnce(&mut Main) + 'static) -> Self {
        let run: Run = Box::new(move |main, _| run(main));
        self.other = Some((label.to_owned(), Some(run)));
        self
    }

    /// Another button, which does not close the message. `run` hears the message's number.
    #[must_use]
    pub fn keeping(mut self, label: &str, run: impl Fn(&mut Main, u64) + 'static) -> Self {
        self.kept.push((label.to_owned(), Rc::new(run)));
        self
    }

    /// The [`Notice::action`] button opens something: pressed for a server out of sight, the
    /// window goes there.
    #[must_use]
    pub fn action_goes(mut self) -> Self {
        self.goes.action = true;
        self
    }

    /// The same of the [`Notice::other`] button.
    #[must_use]
    pub fn other_goes(mut self) -> Self {
        self.goes.other = true;
        self
    }

    /// The same of the [`Notice::keeping`] button added last.
    #[must_use]
    pub fn kept_goes(mut self) -> Self {
        self.goes.kept.extend(self.kept.len().checked_sub(1));
        self
    }

    /// More than words, so it is this server's alone: it has a button, which acts here, or
    /// what will take its place comes from here.
    fn bound(&self) -> bool {
        self.button.is_some()
            || self.other.is_some()
            || !self.kept.is_empty()
            || self.kind == Kind::Loading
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
    pub fn below_tools(mut self) -> Self {
        self.below_tools = true;
        self
    }

    #[must_use]
    pub fn no_copy(mut self) -> Self {
        self.copy = false;
        self
    }

    /// Its words name the servers it is of.
    #[must_use]
    pub(crate) fn naming_servers(mut self) -> Self {
        self.named = true;
        self
    }

    /// It is said again by itself where its screen is replaced, so it is not taken over there.
    #[must_use]
    pub(super) fn said_again(mut self) -> Self {
        self.again = true;
        self
    }

    /// Says which server it is of, for one that is shown on another one's screen.
    pub(super) fn said_of(mut self, server: &str) -> Self {
        if self.named {
            return self;
        }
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
    clones: clones::Told,
    pub(crate) stack: Stack<Notice>,
    undos: undo::Undos,
    /// Which one was copied, and until when its button says so.
    copied: Option<(u64, Option<Millis>)>,
    stood: Stood,
    /// The problem with the keybindings file that was warned of last.
    keybindings: Option<String>,
    /// When the server saw the freeze that was told last.
    freeze: Option<String>,
    /// What a screen reader was last told of each message, by its number.
    told: HashMap<u64, String>,
    /// A button that goes somewhere was pressed while this server was out of sight: the window
    /// is to show it.
    pub(crate) asks_front: bool,
    /// Where the keyboard was before it went to the messages.
    from: Option<String>,
}

/// How the messages on the screen stood before one of them left.
#[derive(Default)]
struct Stood {
    ids: Vec<u64>,
    place: Place,
    /// The height they have now.
    laid: f32,
    /// How far those behind the front one peeked out below it.
    peeks: f32,
    /// How many left, and until when their place still takes a press.
    until: Option<(usize, Millis)>,
}

/// From where down the window messages stand.
#[derive(Clone, Copy, Default)]
pub(crate) struct Place {
    pub top: f32,
    pub high: f32,
}

impl State {
    fn gone(&self) -> usize {
        let still = |id: &u64| self.stack.entries().iter().any(|entry| entry.id == *id);
        self.stood.ids.iter().filter(|id| !still(id)).count()
    }

    /// Where the messages stood before one of them left, for a moment after it did.
    pub(crate) fn left(&self) -> Option<Place> {
        let Place { top, high } = self.stood.place;
        (self.gone() > 0).then_some(Place {
            top,
            high: high + self.stood.peeks,
        })
    }

    /// The messages are laid out this high.
    pub(crate) fn stands(&mut self, high: f32) {
        self.stood.laid = high;
        if self.gone() == 0 {
            self.stood.place.high = high;
        }
    }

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

    /// Says something at the message field, of the thread it is about, and over the window where
    /// the field cannot be seen.
    pub(crate) fn say(&mut self, thread: Option<&str>, words: impl Into<String>) {
        match thread {
            Some(thread) => self.say_in(Some(thread), words.into()),
            None => self.say_here(words.into()),
        }
    }

    /// The same for the field of the pane that is worked for.
    pub(super) fn say_here(&mut self, words: String) {
        self.notice = Some(words.clone());
        if !self.line_seen() {
            let mut notice = Notice::error(words);
            notice.line = true;
            self.notify(notice);
        }
    }

    /// Whether the line of the message field can be seen: in the field, or on the pages that show
    /// it at their top.
    fn line_seen(&self) -> bool {
        if self.settings_page().is_some() {
            return false;
        }
        match self.page() {
            Some(Page::Issues | Page::Pulls) => true,
            Some(Page::Usage | Page::NewTab | Page::Workflows) => false,
            None => {
                self.new_draft().is_some() || { self.thread_row() }
                    .is_some_and(|row| row.runs_under.is_none())
            }
        }
    }

    fn says_on_screen(&self, notice: &Notice) -> bool {
        let says =
            |main: &Self| main.line_seen() && main.notice.as_deref() == Some(notice.title.as_str());
        notice.line && self.of_panes(says).contains(&true)
    }

    /// Says the server's words where it refused because the session may not ask this: for what the
    /// web app lets fail without a word.
    pub(super) fn say_denied(&mut self, title: &str, refusal: &Refusal) {
        if refusal.tag == "EnvironmentAuthorizationError" {
            self.notify(Notice::error(title).text(refusal_words(refusal)));
        }
    }

    /// Another message in the place of the one numbered `id`, with its whole time: "Cloning…"
    /// becomes "Cloned".
    pub fn replace_notice(&mut self, id: u64, mut notice: Notice) {
        // What came of it is news, also over a dialog. That it still goes on is none.
        let old = self.notices.stack.get_mut(id);
        notice.under = match old {
            Some(old) if notice.kind == Kind::Loading => old.under,
            _ => 0,
        };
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

    pub(super) fn has_notice(&mut self, id: u64) -> bool {
        self.notices.stack.get_mut(id).is_some()
    }

    /// Takes the messages that are only words, the oldest first, and none of a thread.
    pub(super) fn take_plain_notices(&mut self) -> Vec<Notice> {
        let plain: Vec<u64> = { self.notices.stack.entries().iter().rev() }
            .filter(|entry| !entry.item.bound() && entry.item.thread.is_none())
            .map(|entry| entry.id)
            .collect();
        { plain.into_iter() }
            .filter_map(|id| self.notices.stack.remove(id))
            .collect()
    }

    pub fn dismiss_notice(&mut self, id: u64) {
        self.notices.stack.remove(id);
    }

    /// The person closes a message: what only it could give back goes with it.
    pub(crate) fn close_notice(&mut self, id: u64) {
        self.drop_held(id);
        self.connect_notice_left(id, false);
        self.join_notice_left(id, false);
        self.dock_notice_left(id, false);
        self.dismiss_notice(id);
    }

    pub(super) fn dismiss_titled(&mut self, title: &str) {
        let entries = self.notices.stack.entries().iter();
        let titled = entries.filter(|entry| entry.item.title == title);
        let titled: Vec<u64> = titled.map(|entry| entry.id).collect();
        for id in titled {
            self.dismiss_notice(id);
        }
    }

    /// A button of a message was pressed: the second one when `other`.
    pub(crate) fn press_notice(&mut self, id: u64, other: bool, tx: &mut Tx) {
        if self.just_asked(id) || self.connect_notice_moved(id, tx) {
            return;
        }
        self.connect_notice_left(id, true);
        self.join_notice_left(id, true);
        self.dock_notice_left(id, !other);
        let run = self.notices.stack.remove(id).and_then(|notice| {
            let Notice {
                button,
                other: second,
                goes,
                ..
            } = notice;
            if other {
                second.map(|button| (button, goes.other))
            } else {
                button.map(|button| (button, goes.action))
            }
        });
        // The button may take the keyboard somewhere else than it came from.
        self.leave_notices(tx);
        if let Some(((_, Some(run)), goes)) = run {
            self.goes_there(goes);
            run(self, tx);
        }
    }

    /// A button that keeps its message was pressed.
    pub(crate) fn press_kept(&mut self, id: u64, at: usize) {
        let notice = self.notices.stack.get_mut(id);
        let kept = notice.and_then(|notice| {
            let (_, run) = notice.kept.get(at)?;
            Some((Rc::clone(run), notice.goes.kept.contains(&at)))
        });
        if let Some((run, goes)) = kept {
            self.goes_there(goes);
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
            entry.item.kind == Kind::Error || (stays && !entry.item.again)
        });
        let errors: Vec<u64> = errors.map(|entry| entry.id).collect();
        for id in errors {
            if let Some(mut notice) = old.stack.remove(id) {
                (notice.button, notice.other) = (None, None);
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
            let from = tx.focused_path().map(str::to_owned);
            let outside = |path: &String| path.split('/').all(|step| step != NOTICES);
            if let Some(from) = from.filter(outside) {
                self.notices.from = Some(from);
            }
            tx.focus_next_in(NOTICES, true);
        }
        shown
    }

    /// The last message went while the keyboard was on it: it goes back to where it was before it
    /// came to the messages. What a button of the message asks for after this wins.
    pub(crate) fn leave_notices(&mut self, tx: &mut Tx) {
        if self.any_notice_shown() || !tx.focus_within(NOTICES) {
            return;
        }
        let Some(from) = self.notices.from.take() else {
            return;
        };
        match from.rsplit_once('/') {
            Some((scope, key)) => tx.focus_in_path(scope, key, true),
            None => tx.focus(from, true),
        }
    }

    /// Has a screen reader say every message that is new, or says something else than before:
    /// its title, its words and the names of its buttons; an error at once, the others when the
    /// reader is quiet.
    fn tell_notices(&mut self, tx: &mut Tx) {
        let mut told = std::mem::take(&mut self.notices.told);
        let entries = self.notices.stack.entries();
        told.retain(|id, _| entries.iter().any(|entry| entry.id == *id));
        for entry in entries.iter().rev() {
            let notice = &entry.item;
            if !self.shows_notice(notice) {
                continue;
            }
            let words = said(notice);
            if told.get(&entry.id) != Some(&words) {
                let how = match notice.kind {
                    Kind::Error => LiveRegion::Assertive,
                    _ => LiveRegion::Polite,
                };
                tx.announce(words.clone(), how);
                told.insert(entry.id, words);
            }
        }
        self.notices.told = told;
    }

    pub(super) fn any_notice_shown(&self) -> bool {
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
        notice.under == 0
            && !self.says_on_screen(notice)
            && notice.thread.as_deref().is_none_or(|thread| {
                // No thread of a server out of sight is on the window.
                !self.aside
                    && self.settings_page().is_none()
                    && !self.covers_panes()
                    && self.pane_of(thread).is_some()
            })
    }

    /// This server is out of sight and has a message that bringing it over would break: its
    /// button, or what will take its place, is this server's. It is drawn from here.
    pub(crate) fn speaks_from_aside(&self) -> bool {
        self.aside
            && self.notices.stack.entries().iter().any(|entry| {
                let notice = &entry.item;
                notice.bound() && self.shows_notice(notice)
            })
    }

    /// A button was pressed or a question raised that needs this server on the window.
    pub(super) fn goes_there(&mut self, goes: bool) {
        self.notices.asks_front |= goes && self.aside;
    }

    /// Another dialog came over the window: what is shown goes under it.
    fn notices_under(&mut self, dialog: usize, now: Millis) {
        self.notices.stack.stop(now);
        let all = self.notices.stack.items_mut();
        for notice in all.filter(|notice| notice.under == 0) {
            notice.under = dialog;
        }
    }

    /// Only so many dialogs are open still: what stood under the others is shown again.
    fn notices_back(&mut self, open: usize) {
        let all = self.notices.stack.items_mut();
        for notice in all.filter(|notice| notice.under > open) {
            notice.under = 0;
        }
    }

    fn tick_notices(&mut self, now: Millis) -> bool {
        let cloning = self.tell_clones();
        // What is no longer drawn does not say that the pointer or the keyboard left it.
        if !self.any_notice_shown() {
            self.hold_notices(Hold::Pointer, false, now);
            self.hold_notices(Hold::Keyboard, false, now);
        }
        // The field has been come back to: what it says is not said twice.
        let read: Vec<u64> = { self.notices.stack.entries().iter() }
            .filter(|entry| self.says_on_screen(&entry.item))
            .map(|entry| entry.id)
            .collect();
        let back = !read.is_empty();
        for id in read {
            self.notices.stack.remove(id);
        }
        let shown: Vec<_> = self.of_panes(|main| main.thread_id().map(str::to_owned));
        let covered = self.settings_page().is_some() || self.covers_panes();
        let gone = self.notices.stack.tick(now, |notice| {
            notice.under == 0
                && notice.thread.as_deref().is_none_or(|of| {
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
        let left = self.tick_left(now);
        gone || said || back || cloning || left
    }

    /// True when the place of one that left is free again.
    fn tick_left(&mut self, now: Millis) -> bool {
        let gone = self.notices.gone();
        let until = self.notices.stood.until.filter(|(of, _)| *of == gone);
        let over = until.is_some_and(|(_, at)| at <= now);
        if gone > 0 && !over {
            self.notices.stood.until = until.or(Some((gone, now + LEAVING)));
            return false;
        }
        let ids: Vec<u64> = visible(self).into_iter().map(|(id, _)| id).collect();
        let place = Place {
            top: top(self),
            high: self.notices.stood.laid,
        };
        let behind = if self.notices.stack.is_spread() {
            0
        } else {
            u8::try_from(ids.len().saturating_sub(1)).unwrap_or(0)
        };
        self.notices.stood = Stood {
            ids,
            peeks: PEEK * f32::from(behind),
            place,
            laid: place.high,
            until: None,
        };
        over
    }

    fn notices_due(&self) -> Option<Millis> {
        let copied = self.notices.copied.and_then(|(_, until)| until);
        let undo = self.notices.undos.due();
        let left = self.notices.stood.until.map(|(_, at)| at);
        [self.notices.stack.next_due(), copied, undo, left]
            .into_iter()
            .flatten()
            .min()
    }
}

impl App {
    /// These dialogs are open over the window now, each over the one before. The messages that stood
    /// there when one came, of every server, come back when it goes; also where it took the place of
    /// another, as the next question of SSH does. False when it is as it was.
    pub(crate) fn dialogs_are(&mut self, open: Open) -> bool {
        let before = std::mem::replace(&mut self.dialogs, open);
        if before == open {
            return false;
        }
        let now = self.time();
        let turn = |main: &mut Main| {
            main.notices_back(open.cards);
            if open.came != before.came {
                main.notices_under(open.cards, now);
            }
        };
        if let Some(main) = self.main_mut() {
            turn(main);
        }
        self.machines.every_parked().for_each(turn);
        true
    }
}

/// A message as it is read: its title, its words, and what its buttons are called.
fn said(notice: &Notice) -> String {
    let kept = notice.kept.iter().map(|(label, _)| label.as_str());
    let buttons = [&notice.other, &notice.button].into_iter().flatten();
    let buttons = kept.chain(buttons.map(|(label, _)| label.as_str()));
    let words = notice
        .text
        .as_deref()
        .filter(|words| !words.trim().is_empty());
    let parts = std::iter::once(notice.title.as_str())
        .chain(words)
        .chain(buttons);
    let mut all = String::new();
    for part in parts {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if !all.is_empty() {
            if !all.ends_with(['.', '!', '?', ':', '…']) {
                all.push('.');
            }
            all.push(' ');
        }
        all.push_str(part);
    }
    all
}

/// Takes away what is over, and asks to be woken for the next. True when there is something new to
/// draw.
pub(super) fn poll(app: &mut App, now: Millis, wakes: &mut Wakes, tx: &mut Tx) -> bool {
    spoken::poll(app, now, tx);
    let fresh =
        app.main().is_some_and(Main::undo_is_fresh) || { app.machines.every_parked_by_id() }
            .any(|(_, there)| there.undo_is_fresh());
    if fresh {
        if let Some(main) = app.main_mut() {
            main.restart_undos();
        }
        app.machines.every_parked().for_each(Main::restart_undos);
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    main.pass_notices_on();
    main.notices.undos.speak(tx);
    let mut changed = main.tick_notices(now);
    changed |= main.expire_undos(now);
    main.tell_notices(tx);
    let mut due = main.notices_due();
    // What was done to a row of another server is offered back in the same place.
    for there in app.machines.every_parked() {
        there.notices.undos.speak(tx);
        changed |= there.expire_undos(now);
        // What is drawn of a server out of sight has its time there.
        if there.speaks_from_aside() {
            changed |= there.tick_notices(now);
            due = due.into_iter().chain(there.notices_due()).min();
        }
        due = due.into_iter().chain(there.notices.undos.due()).min();
    }
    wakes.at(WAKE, due);
    changed
}
