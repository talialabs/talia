//! What is written on a pull request's page: reviews and comments, replies, resolving and
//! reactions.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::commits::{pulls, refusal_words};
use talia_native_client::pull_code::comments::{self, Held};
use talia_native_client::pull_talk::{self, Drafts, Edited};
use talia_native_client::reactions::{self, Reaction};
use talia_native_client::time::Millis;
use talia_native_client::{Call, Refusal, Store, pull_review};

use super::comment_help::Field;
use super::commits::pulls::Shown;
use super::dictation::Press;
use super::notices::Notice;
use super::{Main, PaneId};

/// The most pages of one thread that a save reads on through.
const PAGES: u32 = 100;

/// How long "close with comment" waits for its second press, and how soon it takes one, as the
/// merge button does.
const ASKS_FOR: Millis = 3_000;
const TOO_SOON: Millis = 400;

/// The host's work, which can take a while.
const WITHIN: Duration = Duration::from_secs(120);

const COMMENT: &str = "pullRequests.comment";
const REVIEW: &str = "pullRequests.submitReview";
const REPLY: &str = "pullRequests.replyToThread";
const RESOLVE: &str = "pullRequests.setThreadResolution";
const REACT: &str = "pullRequests.setReaction";
const UPDATE_COMMENT: &str = "pullRequests.updateComment";

/// The composer's verdicts, as a draft names them.
const MODES: [&str; 3] = ["comment", "approve", "request-changes"];

/// What one request of a page is for: one at a time of each.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Slot {
    Composer,
    /// The composer's review, among those that were not heard of.
    Review,
    Thread(String),
}

/// A reaction pressed and not yet read back.
struct Pressed {
    content: &'static str,
    wanted: bool,
    number: u64,
    saved: bool,
}

/// A comment being rewritten.
struct Rewrite {
    field: TextEdit,
    /// What the host had when the rewriting began, or when it was last found changed.
    from: String,
    /// What the host was found to have instead, which is shown before anything goes over it, and
    /// when.
    changed: Option<(String, Millis)>,
    /// The thread the comment is in, which says where it is read.
    thread: Option<String>,
    /// The pages asked for to find it again since it was opened.
    reached: u32,
}

/// By page; what is typed stays while the app runs.
#[derive(Default)]
pub struct State {
    blank: TextEdit,
    modes: HashMap<String, &'static str>,
    /// The comments' words.
    drafts: HashMap<String, TextEdit>,
    /// The reviews' summaries.
    summaries: HashMap<String, TextEdit>,
    /// Pages whose summary may already be posted as a note.
    doubted: HashSet<String>,
    /// The comments and replies that went out and were not heard of.
    maybe: HashSet<(String, Slot)>,
    /// Comments on lines that wait for the review, by page.
    pub(super) held: HashMap<String, Vec<Held>>,
    /// The page whose "close with comment" was pressed once, the words it was pressed for, and
    /// when.
    closing: Option<(String, String, Millis)>,
    /// Comments being rewritten, by page and id; the words stay while the app runs.
    rewrites: HashMap<(String, String), Rewrite>,
    /// The comment whose field is open, by page.
    editing: HashMap<String, String>,
    /// By page and thread.
    replies: HashMap<(String, String), TextEdit>,
    /// The thread whose reply field is open, by page.
    replying: HashMap<String, String>,
    /// Resolved threads that were opened.
    unfolded: HashSet<(String, String)>,
    sending: HashMap<(String, Slot), u64>,
    /// By page and subject ("" for the description).
    pressed: HashMap<(String, String), Vec<Pressed>>,
    /// The "add a reaction" menu that is open: its page and its button's key.
    reacting: Option<(String, String)>,
    /// The page whose review is open at "Finish review", over the page.
    finishing: Option<String>,
    pub(super) store: Option<Store>,
    environment: String,
    /// The drafts as they were last written.
    kept: Drafts,
    /// The last write failed, and that was said.
    unwritten: bool,
    tries: u64,
    pub(super) list: super::pull_talk_list::State,
    /// The pane and the field a press has just opened: it takes the keyboard as it is first drawn.
    /// The diff and the timeline make their fields anew as they are scrolled to, and one made anew
    /// must not take the words from wherever they are being typed by then.
    appearing: Option<(String, Field)>,
}

impl State {
    /// The new screen's drafts were read from the disk; the old one's are what is true now.
    /// True when something that writes was still on its way: its answer will not come.
    pub(super) fn take_over(&mut self, old: Self) -> bool {
        let on_its_way =
            !old.sending.is_empty() || old.pressed.values().flatten().any(|one| !one.saved);
        self.modes = old.modes;
        self.drafts = old.drafts;
        self.summaries = old.summaries;
        self.held = old.held;
        self.doubted = old.doubted;
        self.maybe = old.maybe;
        self.replies = old.replies;
        self.rewrites = old.rewrites;
        self.editing = old.editing;
        self.replying = old.replying;
        self.unfolded = old.unfolded;
        self.list = old.list;
        on_its_way
    }

    /// An activity was read: what the host has saved is in it.
    pub(super) fn read_back(&mut self, page: &str) {
        for ((of, _), pressed) in &mut self.pressed {
            if of == page {
                pressed.retain(|one| !one.saved);
            }
        }
    }
}

/// Where a write goes and what is said if it fails.
struct Write {
    shown: Shown,
    slot: Slot,
    number: u64,
    failed: &'static str,
    hint: &'static str,
    /// Set where the host may take only a part: the held comments first doubted by this send.
    partly: Option<Vec<String>>,
    /// The summary was first doubted by this send.
    doubts_summary: bool,
    /// Set where what it sends is noted as gone out: what it is noted as, and true where this
    /// try first noted it, and no earlier one left it in doubt.
    noted: Option<(Slot, bool)>,
    /// When it was pressed, where the host is read before the words go.
    pressed: Option<Millis>,
}

impl Main {
    fn talk_key(&self) -> Option<String> {
        self.shown_pull().map(|shown| shown.key)
    }

    /// The key of the page that is shown, for a press on what is drawn of it.
    #[must_use]
    pub fn pull_key(&self) -> Option<String> {
        self.talk_key()
    }

    /// Whether what was drawn for this page is still what a press on it means.
    fn talk_on(&self, page: &str) -> bool {
        self.pull_may_write() && self.talk_key().as_deref() == Some(page)
    }

    /// Takes up what was being written the last time.
    pub fn load_pull_drafts(&mut self, store: Store, environment: String) {
        self.pull_talk.kept = store.pull_drafts(&environment);
        for (page, draft) in &self.pull_talk.kept {
            let words = |from: &str| TextEdit::new(from);
            let summary = draft.summary.as_deref().unwrap_or_default();
            let (text, summary) = (words(&draft.text), words(summary));
            self.pull_talk.drafts.insert(page.clone(), text);
            self.pull_talk.summaries.insert(page.clone(), summary);
            if draft.summary_unsure {
                self.pull_talk.doubted.insert(page.clone());
            }
            if !draft.comments.is_empty() {
                let held = draft.comments.clone();
                self.pull_talk.held.insert(page.clone(), held);
            }
            if draft.text_unsure {
                self.pull_talk.maybe.insert((page.clone(), Slot::Composer));
            }
            if draft.review_unsure {
                self.pull_talk.maybe.insert((page.clone(), Slot::Review));
            }
            for thread in &draft.replies_unsure {
                let slot = Slot::Thread(thread.clone());
                self.pull_talk.maybe.insert((page.clone(), slot));
            }
            for (thread, words_of) in &draft.replies {
                let at = (page.clone(), thread.clone());
                self.pull_talk.replies.insert(at, words(words_of));
            }
            if let Some(thread) = &draft.replying {
                self.pull_talk.replying.insert(page.clone(), thread.clone());
            }
            for (id, edit) in &draft.edits {
                let rewrite = Rewrite {
                    field: words(&edit.words),
                    from: edit.from.clone(),
                    changed: edit.changed.clone().map(|theirs| (theirs, 0)),
                    thread: edit.thread.clone(),
                    reached: 0,
                };
                let at = (page.clone(), id.clone());
                self.pull_talk.rewrites.insert(at, rewrite);
            }
            if let Some(id) = &draft.editing {
                self.pull_talk.editing.insert(page.clone(), id.clone());
            }
            let mode = MODES
                .iter()
                .find(|mode| draft.mode.as_deref() == Some(**mode));
            if let Some(mode) = mode {
                self.pull_talk.modes.insert(page.clone(), mode);
            }
        }
        self.pull_talk.environment = environment;
        self.pull_talk.list.filter = store.pull_comment_filter();
        self.pull_talk.store = Some(store);
    }

    /// Writes down the drafts where they changed, and closes a reaction menu of a page that is
    /// no longer shown.
    pub(crate) fn keep_pull_talk(&mut self) -> bool {
        let shown = self.talk_key();
        let left = { self.pull_talk.reacting.as_ref() }
            .is_some_and(|(page, _)| Some(page) != shown.as_ref());
        if left {
            self.pull_talk.reacting = None;
        }
        let disarmed = { self.pull_talk.closing.as_ref() }.is_some_and(|(page, words, _)| {
            Some(page) != shown.as_ref() || *words != self.pull_draft().text
        });
        if disarmed {
            self.pull_talk.closing = None;
        }
        left | disarmed | self.write_pull_drafts()
    }

    /// The drafts as they are on this screen.
    pub(super) fn pull_drafts_now(&self) -> Drafts {
        let held = &self.pull_talk;
        let mut drafts = Drafts::new();
        for (page, comment) in &held.drafts {
            if !comment.text.trim().is_empty() {
                drafts.entry(page.clone()).or_default().text = comment.text.clone();
            }
        }
        for (page, summary) in &held.summaries {
            if !summary.text.trim().is_empty() {
                drafts.entry(page.clone()).or_default().summary = Some(summary.text.clone());
            }
        }
        for (page, comments) in &held.held {
            if !comments.is_empty() {
                drafts.entry(page.clone()).or_default().comments = comments.clone();
            }
        }
        for ((page, thread), reply) in &held.replies {
            if !reply.text.trim().is_empty() {
                let draft = drafts.entry(page.clone()).or_default();
                draft.replies.insert(thread.clone(), reply.text.clone());
                let at = (page.clone(), Slot::Thread(thread.clone()));
                if held.maybe.contains(&at) {
                    draft.replies_unsure.insert(thread.clone());
                }
                if held.replying.get(page) == Some(thread) {
                    draft.replying = Some(thread.clone());
                }
            }
        }
        for ((page, id), one) in &held.rewrites {
            // One that changes nothing loses nothing.
            if !one.field.text.trim().is_empty() && one.field.text != one.from {
                let draft = drafts.entry(page.clone()).or_default();
                let edit = Edited {
                    words: one.field.text.clone(),
                    from: one.from.clone(),
                    thread: one.thread.clone(),
                    changed: one.changed.as_ref().map(|(theirs, _)| theirs.clone()),
                };
                draft.edits.insert(id.clone(), edit);
                if held.editing.get(page) == Some(id) {
                    draft.editing = Some(id.clone());
                }
            }
        }
        for (page, slot) in &held.maybe {
            if *slot == Slot::Review && held.modes.get(page) == Some(&"approve") {
                drafts.entry(page.clone()).or_default();
            }
        }
        for (page, draft) in &mut drafts {
            // Also an empty one is written, which tells this file from an old one.
            draft.summary.get_or_insert_default();
            draft.mode = held.modes.get(page).map(|mode| (*mode).to_owned());
            let summary = draft.summary.as_deref().unwrap_or_default();
            draft.summary_unsure = !summary.is_empty() && held.doubted.contains(page);
            let at = (page.clone(), Slot::Composer);
            draft.text_unsure = !draft.text.is_empty() && held.maybe.contains(&at);
            let at = (page.clone(), Slot::Review);
            // Not of a review whose words and line comments were all taken back.
            let something = !draft.summary.as_deref().unwrap_or_default().is_empty()
                || !draft.comments.is_empty()
                || draft.mode.as_deref() == Some("approve");
            draft.review_unsure = something && held.maybe.contains(&at);
        }
        drafts
    }

    /// True when it had to be said that they could not be written.
    fn write_pull_drafts(&mut self) -> bool {
        let drafts = self.pull_drafts_now();
        let held = &mut self.pull_talk;
        // Words that were taken back doubt nothing that is typed after them.
        held.maybe.retain(|(page, slot)| {
            drafts.get(page).is_some_and(|draft| match slot {
                Slot::Composer => draft.text_unsure,
                Slot::Review => draft.review_unsure,
                Slot::Thread(thread) => draft.replies_unsure.contains(thread),
            })
        });
        if drafts == held.kept {
            return false;
        }
        let failed = { held.store.as_ref() }
            .and_then(|store| store.keep_pull_drafts(&held.environment, &drafts).err());
        match failed {
            None => {
                held.kept = drafts;
                held.unwritten = false;
                false
            }
            // Not taken as written: it is tried again.
            Some(error) => {
                if std::mem::replace(&mut held.unwritten, true) {
                    return false;
                }
                let notice = Notice::error("The unsent comment could not be saved");
                self.notify(notice.text(error.to_string()));
                true
            }
        }
    }

    /// The chosen one of the composer's verdicts, else the first offered.
    #[must_use]
    pub fn pull_mode(&self) -> Option<&'static str> {
        let detail = self.pull_page()?.detail.as_ref()?;
        let offered = pull_talk::modes(detail);
        let chosen = self
            .talk_key()
            .and_then(|key| self.pull_talk.modes.get(&key).copied());
        // Where a plain comment is not offered, no verdict is chosen for the person.
        chosen
            .filter(|mode| offered.contains(mode))
            .or_else(|| offered.contains(&"comment").then_some("comment"))
    }

    pub fn set_pull_mode(&mut self, mode: &'static str) {
        if let Some(key) = self.talk_key() {
            self.pull_talk.modes.insert(key, mode);
        }
    }

    /// Whether a review was begun: line comments are held, or a summary was typed.
    #[must_use]
    pub(crate) fn pull_review_started(&self) -> bool {
        let summary = self
            .talk_key()
            .and_then(|key| self.pull_talk.summaries.get(&key));
        summary.is_some_and(|summary| !summary.text.trim().is_empty())
            || !self.pull_held().is_empty()
    }

    pub(crate) fn open_pull_review(&mut self) {
        self.pull_talk.finishing = self.talk_key();
    }

    pub(crate) fn close_pull_review(&mut self) {
        self.pull_talk.finishing = None;
    }

    /// The review of the page that is shown is open at "Finish review": the composer is there and
    /// not under the conversation.
    #[must_use]
    pub(crate) fn pull_review_at_button(&self) -> bool {
        self.pull_talk.finishing.is_some() && self.pull_talk.finishing == self.talk_key()
    }

    /// Whether the composer holds a review's summary rather than a comment.
    #[must_use]
    pub fn pull_reviewing(&self) -> bool {
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return false;
        };
        let started = self
            .talk_key()
            .and_then(|key| self.pull_talk.summaries.get(&key))
            .is_some_and(|summary| !summary.text.trim().is_empty());
        let started = started || !self.pull_held().is_empty();
        pull_talk::sends_review(detail, self.pull_mode(), started)
    }

    #[must_use]
    pub fn pull_draft(&self) -> &TextEdit {
        let fields = if self.pull_reviewing() {
            &self.pull_talk.summaries
        } else {
            &self.pull_talk.drafts
        };
        let held = self.talk_key().and_then(|key| fields.get(&key));
        held.unwrap_or(&self.pull_talk.blank)
    }

    pub(crate) fn pull_draft_mut(&mut self, pane: PaneId) -> Option<&mut TextEdit> {
        let key = self.with_pane(pane, Self::talk_key)??;
        let fields = if self.with_pane(pane, Self::pull_reviewing)? {
            &mut self.pull_talk.summaries
        } else {
            &mut self.pull_talk.drafts
        };
        Some(fields.entry(key).or_default())
    }

    /// Whether "close with comment" waits for its second press.
    #[must_use]
    pub fn pull_close_armed(&self) -> bool {
        { self.pull_talk.closing.as_ref() }
            .is_some_and(|(page, ..)| self.talk_key().as_ref() == Some(page))
    }

    /// Stops asking where it has asked long enough. True when something changed.
    pub(super) fn pull_talk_tick(&mut self, now: Millis) -> bool {
        let over = { self.pull_talk.closing.as_ref() }.is_some_and(|(.., at)| at + ASKS_FOR <= now);
        if over {
            self.pull_talk.closing = None;
        }
        over
    }

    pub(super) fn pull_talk_changes_at(&self) -> Option<Millis> {
        let asked = self.pull_talk.closing.as_ref();
        asked.map(|(.., at)| at + ASKS_FOR)
    }

    /// Posts the comment and then closes the pull request, or opens it again. Closing takes a
    /// second press.
    pub fn comment_and(&mut self, page: &str, action: &'static str, now: Millis) {
        if !self.talk_on(page) || self.pull_reviewing() || self.pull_stack_held() {
            return;
        }
        let body = self.pull_draft().text.clone();
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        // While it records, the words are still to come.
        let empty = body.trim().is_empty() && !self.field_is_held(Field::Draft);
        if empty || pull_talk::follow_up(detail) != Some(action) {
            return;
        }
        if action == "close" {
            self.note_time(now);
            let asked = { self.pull_talk.closing.as_ref() }
                .filter(|(of, words, at)| of == page && *words == body && now < at + ASKS_FOR);
            let Some(&(_, _, at)) = asked else {
                self.pull_talk.closing = Some((page.to_owned(), body, now));
                return;
            };
            // The second of a double click is no answer.
            if now < at + TOO_SOON {
                return;
            }
        }
        self.pull_talk.closing = None;
        let press = Press::And {
            page: page.to_owned(),
            action,
        };
        if !self.field_send_waits(Field::Draft, press) {
            self.post_comment_and(page, action);
        }
    }

    /// Posts the comment and then does the action, which has been confirmed.
    pub(super) fn post_comment_and(&mut self, page: &str, action: &'static str) {
        if !self.talk_on(page) || self.pull_reviewing() || self.pull_stack_held() {
            return;
        }
        let body = self.pull_draft().text.clone();
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        if body.trim().is_empty() || pull_talk::follow_up(detail) != Some(action) {
            return;
        }
        let kind = detail.provider.clone();
        let failed = "Could not post the comment";
        let Some(mut write) =
            self.talk_start(Slot::Composer, failed, "The host refused the comment.")
        else {
            return;
        };
        self.note_going_out(&mut write, Slot::Composer);
        let mut payload = write.shown.payload.clone();
        payload["body"] = body.trim().into();
        let call = Call::change(COMMENT, payload).within(WITHIN);
        self.call(call, move |main, answer| {
            let at = (write.shown.key.clone(), write.slot.clone());
            if main.pull_talk.sending.get(&at) != Some(&write.number) {
                return;
            }
            main.note_heard(&write, &answer);
            if let Err(refusal) = answer {
                main.pull_talk.sending.remove(&at);
                main.talk_failed(&refusal, write.shown.number, write.failed, write.hint);
                if !refusal.never_sent() {
                    main.reread_pull(write.shown);
                }
                return;
            }
            if let Some(draft) = main.pull_talk.drafts.get_mut(&write.shown.key)
                && draft.text == body
            {
                draft.replace_text(String::new());
            }
            main.act_after_comment(write, action, &kind);
        });
    }

    /// The second half of "with comment": the composer stays busy until it is answered.
    fn act_after_comment(&mut self, write: Write, action: &'static str, kind: &str) {
        // A stack action may have begun while the comment was on its way.
        if self.pull_stack_holds(&write.shown) {
            let at = (write.shown.key.clone(), write.slot.clone());
            self.pull_talk.sending.remove(&at);
            let failed = pull_review::failed_words(action, kind);
            let said = format!(
                "#{}: its stack is being worked on. The comment was posted.",
                write.shown.number
            );
            self.notify(Notice::error(failed).text(said));
            return self.reread_pull(write.shown);
        }
        let mut payload = write.shown.payload.clone();
        payload["action"] = action.into();
        let failed = pull_review::failed_words(action, kind);
        let hint = pull_review::hint_words(action, kind);
        let call = Call::change(pulls::RUN_ACTION, payload).within(WITHIN);
        self.call(call, move |main, answer| {
            let at = (write.shown.key.clone(), write.slot.clone());
            if main.pull_talk.sending.get(&at) != Some(&write.number) {
                return;
            }
            main.pull_talk.sending.remove(&at);
            match answer {
                Err(refusal) if refusal.never_sent() => {
                    let words = refusal_words(&refusal);
                    let number = write.shown.number;
                    let said = format!("#{number}: {words} The comment was posted.");
                    main.notify(Notice::error(failed).text(said));
                }
                Err(refusal) => main.talk_failed(&refusal, write.shown.number, &failed, &hint),
                Ok(_) => {}
            }
            // Also where it failed: the comment is in.
            main.reread_pull(write.shown);
        });
    }

    /// The thread whose reply field is open on the shown page.
    #[must_use]
    pub fn pull_replying(&self) -> Option<&str> {
        let key = self.talk_key()?;
        self.pull_talk.replying.get(&key).map(String::as_str)
    }

    #[must_use]
    pub fn pull_reply(&self) -> &TextEdit {
        let held = self.talk_key().and_then(|key| {
            let thread = self.pull_talk.replying.get(&key)?.clone();
            self.pull_talk.replies.get(&(key, thread))
        });
        held.unwrap_or(&self.pull_talk.blank)
    }

    pub(crate) fn pull_reply_mut(&mut self, pane: PaneId) -> Option<&mut TextEdit> {
        let key = self.with_pane(pane, Self::talk_key)??;
        let thread = self.pull_talk.replying.get(&key)?.clone();
        Some(self.pull_talk.replies.entry((key, thread)).or_default())
    }

    /// The comment whose field is open on the shown page, and the words in it.
    #[must_use]
    pub fn pull_rewriting(&self) -> Option<(&str, &TextEdit)> {
        let key = self.talk_key()?;
        let id = self.pull_talk.editing.get(&key)?;
        let one = self.pull_talk.rewrites.get(&(key, id.clone()))?;
        Some((id, &one.field))
    }

    /// What the host has now, where Save found the comment changed since the rewriting began.
    #[must_use]
    pub fn pull_rewrite_changed(&self) -> Option<&str> {
        let key = self.talk_key()?;
        let id = self.pull_talk.editing.get(&key)?.clone();
        self.pull_talk
            .rewrites
            .get(&(key, id))?
            .changed
            .as_ref()
            .map(|(now, _)| now.as_str())
    }

    pub(crate) fn pull_rewriting_mut(&mut self, pane: PaneId) -> Option<&mut TextEdit> {
        let key = self.with_pane(pane, Self::talk_key)??;
        let id = self.pull_talk.editing.get(&key)?.clone();
        let one = self.pull_talk.rewrites.get_mut(&(key, id))?;
        Some(&mut one.field)
    }

    /// Opens a comment's words for rewriting; one field at a time, and what was typed in another
    /// is there when it is opened again.
    pub fn rewrite_pull_comment(&mut self, id: &str, body: &str) {
        let Some(key) = self.talk_key() else { return };
        self.pull_talk.editing.insert(key.clone(), id.to_owned());
        let talk = self.pull_page().and_then(|page| page.talk.as_ref());
        let thread = talk.and_then(|talk| pull_talk::thread_of(talk, id));
        let thread = thread.map(|thread| thread.id.clone());
        let at = (key, id.to_owned());
        self.pull_talk
            .rewrites
            .entry(at)
            .or_insert_with(|| Rewrite {
                field: TextEdit::new(body),
                from: body.to_owned(),
                changed: None,
                thread,
                reached: 0,
            })
            .reached = 0;
        self.pull_field_appears(Field::Rewrite);
    }

    /// An edit that is open on a comment the read left on a later page: the thread is read on
    /// until it is there.
    pub(crate) fn reach_pull_rewrite(&mut self, page: &str) {
        if self.pull_key().as_deref() != Some(page) {
            return;
        }
        let Some(id) = self.pull_talk.editing.get(page) else {
            return;
        };
        let at = (page.to_owned(), id.clone());
        let thread = { self.pull_talk.rewrites.get(&at) }.and_then(|one| one.thread.clone());
        let talk = self.pull_page().and_then(|page| page.talk.as_ref());
        let next = talk.filter(|talk| pull_talk::body_of(talk, &at.1).is_none());
        let next = next.and_then(|talk| {
            talk.items.iter().find_map(|item| match item {
                pull_talk::Item::Thread(one) if Some(&one.id) == thread.as_ref() => {
                    Some((one.id.clone(), one.cursor.clone()?))
                }
                _ => None,
            })
        });
        // A host whose places go round is not asked for ever.
        if let Some((thread, cursor)) = next
            && let Some(one) = self.pull_talk.rewrites.get_mut(&at)
            && one.reached < PAGES
        {
            one.reached += 1;
            self.load_more_pull_comments(page, &thread, &cursor);
        }
    }

    /// Words being written over a comment that the host no longer has, and its id. They are
    /// shown apart from the conversation until they are discarded.
    #[must_use]
    pub fn pull_rewrite_gone(&self) -> Option<(&str, &TextEdit)> {
        let talk = self.pull_page()?.talk.as_ref()?;
        let key = self.talk_key()?;
        { self.pull_talk.rewrites.iter() }
            .filter(|((page, id), one)| {
                // Gone only where its thread was read to the end.
                *page == key
                    && pull_talk::body_of(talk, id).is_none()
                    && !pull_talk::may_be_ahead(talk, one.thread.as_deref())
            })
            .min_by_key(|((_, id), _)| id)
            .map(|((_, id), one)| (id.as_str(), &one.field))
    }

    pub(crate) fn pull_gone_mut(&mut self, pane: PaneId) -> Option<&mut TextEdit> {
        let at = self.with_pane(pane, |main| {
            Some((main.talk_key()?, main.pull_rewrite_gone()?.0.to_owned()))
        })??;
        let one = self.pull_talk.rewrites.get_mut(&at)?;
        Some(&mut one.field)
    }

    pub fn cancel_pull_rewrite(&mut self, page: &str, id: &str) {
        if self.talk_key().as_deref() != Some(page) {
            return;
        }
        let at = (page.to_owned(), id.to_owned());
        self.pull_talk.rewrites.remove(&at);
        if self
            .pull_talk
            .editing
            .get(page)
            .is_some_and(|open| open == id)
        {
            self.pull_talk.editing.remove(page);
        }
    }

    fn close_rewrite(&mut self, at: &(String, String)) {
        self.pull_talk.rewrites.remove(at);
        if self.pull_talk.editing.get(&at.0) == Some(&at.1) {
            self.pull_talk.editing.remove(&at.0);
        }
    }

    /// Writes the rewritten comment to the host, which is read first, as for a description. The
    /// field stays open until the host has the words.
    pub fn save_pull_rewrite(&mut self, page: &str, id: &str, kind: &str, now: Millis) {
        if !self.talk_on(page) || self.pull_rewriting().is_none_or(|(open, _)| open != id) {
            return;
        }
        let at = (page.to_owned(), id.to_owned());
        let Some(one) = self.pull_talk.rewrites.get(&at) else {
            return;
        };
        let body = one.field.text.clone();
        let too_soon = one
            .changed
            .as_ref()
            .is_some_and(|(_, at)| now < at + TOO_SOON);
        if body.trim().is_empty() || too_soon {
            return;
        }
        if body == one.from {
            self.close_rewrite(&at);
            return;
        }
        let slot = Slot::Thread(format!("edit:{id}"));
        let failed = "Could not save the comment";
        let Some(write) = self.talk_start(slot, failed, "The host refused it.") else {
            return;
        };
        let kind = kind.to_owned();
        self.note_time(now);
        let write = Write {
            pressed: Some(now),
            ..write
        };
        let payload = json!({ "reference": write.shown.payload });
        // Not `Call::read`, which would be asked again and send the words long after the press.
        let call = Call::change(pulls::INVALIDATE, payload).within(WITHIN);
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.compare_rewrite(write, at, kind, body),
            Err(refusal) => main.rewrite_unread(&write, &refusal_words(&refusal)),
        });
    }

    fn compare_rewrite(&mut self, write: Write, at: (String, String), kind: String, body: String) {
        let payload = write.shown.payload.clone();
        let call = Call::change(pulls::ACTIVITY, payload).within(WITHIN);
        self.call(call, move |main, answer| {
            if !main.still_sending(&write) {
                return;
            }
            match answer {
                Ok(answer) => main.find_rewritten(write, at, kind, body, answer, PAGES),
                Err(refusal) => main.rewrite_unread(&write, &refusal_words(&refusal)),
            }
        });
    }

    fn still_sending(&self, write: &Write) -> bool {
        let slot = (write.shown.key.clone(), write.slot.clone());
        self.pull_talk.sending.get(&slot) == Some(&write.number)
    }

    /// Finds the comment in a fresh activity, which has only the first comments of each thread:
    /// the rest of its thread is read until it is among them.
    fn find_rewritten(
        &mut self,
        write: Write,
        at: (String, String),
        kind: String,
        body: String,
        mut activity: Value,
        pages: u32,
    ) {
        if let Some(now) = pull_talk::body_of(&pull_talk::read(&activity), &at.1) {
            return self.weigh_rewrite(write, at, kind, body, now);
        }
        let thread = { self.pull_talk.rewrites.get(&at) }.and_then(|one| one.thread.clone());
        let next = thread.and_then(|thread| {
            let cursor = pull_talk::cursor_of(&activity, &thread)?;
            Some((thread, cursor))
        });
        let Some((thread, cursor)) = next.filter(|_| pages > 0) else {
            if let Some(loaded) = self.pull_loaded(&at.0) {
                loaded.forget(&at.1);
            }
            self.rewrite_unread(&write, "The comment was not found on the host.");
            return self.reread_pull(write.shown);
        };
        let mut input = write.shown.payload.clone();
        input["threadId"] = thread.clone().into();
        input["cursor"] = cursor.clone().into();
        let call = Call::change(pull_talk::MORE, input).within(WITHIN);
        self.call(call, move |main, answer| {
            if !main.still_sending(&write) {
                return;
            }
            match answer {
                Ok(answer) if pull_talk::add_comments(&mut activity, &thread, &cursor, &answer) => {
                    if let Some(loaded) = main.pull_loaded(&at.0) {
                        loaded.keep(&thread, &answer);
                    }
                    main.find_rewritten(write, at, kind, body, activity, pages - 1);
                }
                Ok(_) => main.rewrite_unread(&write, "The rest of its thread could not be read."),
                Err(refusal) => main.rewrite_unread(&write, &refusal_words(&refusal)),
            }
        });
    }

    /// Sends the words, unless the host has others by now.
    fn weigh_rewrite(
        &mut self,
        write: Write,
        at: (String, String),
        kind: String,
        body: String,
        now: String,
    ) {
        let slot = (write.shown.key.clone(), write.slot.clone());
        let seen = self.time_noted();
        let away = self.talk_key().as_ref() != Some(&at.0)
            || self.pull_talk.editing.get(&at.0) != Some(&at.1);
        let Some(one) = self.pull_talk.rewrites.get_mut(&at) else {
            self.pull_talk.sending.remove(&slot);
            return;
        };
        if now != body && now != one.from {
            one.from.clone_from(&now);
            one.changed = Some((now, seen));
            self.pull_talk.sending.remove(&slot);
            // Where the newer text is not in sight, it is said.
            if away {
                self.not_saved_over(write.failed, write.shown.number);
            }
            self.reread_pull(write.shown);
            return;
        }
        if now == body {
            self.pull_talk.sending.remove(&slot);
            self.close_rewrite(&at);
            self.reread_pull(write.shown);
            return;
        }
        if write
            .pressed
            .is_some_and(|at| self.pressed_too_long_ago(at))
        {
            let why = "Reading it again took more than 15 seconds.";
            return self.rewrite_unread(&write, why);
        }
        let mut payload = write.shown.payload.clone();
        payload["commentId"] = at.1.clone().into();
        payload["kind"] = kind.into();
        payload["body"] = body.clone().into();
        self.talk_send(write, UPDATE_COMMENT, payload, move |main| {
            if let Some(loaded) = main.pull_loaded(&at.0) {
                loaded.edit(&at.1, &body);
            }
            let Some(one) = main.pull_talk.rewrites.get_mut(&at) else {
                return;
            };
            // Words typed since are kept, over what was just written.
            if one.field.text == body {
                main.close_rewrite(&at);
            } else {
                one.from = body;
                one.changed = None;
            }
        });
    }

    /// The host could not be read before the words went: nothing was written.
    fn rewrite_unread(&mut self, write: &Write, words: &str) {
        let slot = (write.shown.key.clone(), write.slot.clone());
        if self.pull_talk.sending.get(&slot) != Some(&write.number) {
            return;
        }
        self.pull_talk.sending.remove(&slot);
        let number = write.shown.number;
        let said = format!("#{number}: {words} Nothing was sent.");
        self.notify(Notice::error(write.failed).text(said));
    }

    /// A save that did not happen because the host's text is another one now.
    pub(super) fn not_saved_over(&mut self, failed: &str, number: u64) {
        let said = format!(
            "#{number}: It was changed on the host since you began. Nothing was sent, and your \
             words are kept."
        );
        self.notify(Notice::error(failed).text(said));
    }

    /// A press has opened this field of a comment in the pane that has the keyboard.
    pub(super) fn pull_field_appears(&mut self, field: Field) {
        self.pull_talk.appearing = Some((self.pane_key(), field));
    }

    /// Whether this is the first time that the field a press opened in this pane is drawn.
    pub(crate) fn pull_field_appeared(&mut self, field: Field) -> bool {
        let here = self.pane_key();
        let first = |one: &mut (String, Field)| one.0 == here && one.1 == field;
        self.pull_talk.appearing.take_if(first).is_some()
    }

    /// Opens the reply field of this thread; a second press closes it, keeping the words.
    pub fn toggle_pull_reply(&mut self, thread: &str) {
        let Some(key) = self.talk_key() else { return };
        if self
            .pull_talk
            .replying
            .get(&key)
            .is_some_and(|open| open == thread)
        {
            self.pull_talk.replying.remove(&key);
        } else {
            self.pull_talk.replying.insert(key, thread.to_owned());
            self.pull_field_appears(Field::Reply);
        }
    }

    #[must_use]
    pub fn pull_unfolded(&self, thread: &str) -> bool {
        self.talk_key()
            .is_some_and(|key| self.pull_talk.unfolded.contains(&(key, thread.to_owned())))
    }

    pub fn toggle_pull_unfolded(&mut self, thread: &str) {
        let Some(key) = self.talk_key() else { return };
        let one = (key, thread.to_owned());
        if !self.pull_talk.unfolded.remove(&one) {
            self.pull_talk.unfolded.insert(one);
        }
    }

    /// Whether the composer's words are on their way.
    #[must_use]
    pub fn pull_sending(&self) -> bool {
        self.talk_key()
            .is_some_and(|key| self.pull_talk.sending.contains_key(&(key, Slot::Composer)))
    }

    /// Whether a review or a comment of this page is on its way.
    pub(super) fn pull_review_on_way(&self, page: &str) -> bool {
        self.pull_talk
            .sending
            .contains_key(&(page.to_owned(), Slot::Composer))
    }

    /// Whether the summary in the field may already be posted.
    #[must_use]
    pub fn pull_summary_doubted(&self) -> bool {
        self.pull_reviewing()
            && !self.pull_draft().text.trim().is_empty()
            && self
                .talk_key()
                .is_some_and(|key| self.pull_talk.doubted.contains(&key))
    }

    /// Whether a reply or a resolving of this thread is on its way.
    #[must_use]
    pub fn pull_thread_busy(&self, thread: &str) -> bool {
        self.talk_key().is_some_and(|key| {
            let slot = (key, Slot::Thread(thread.to_owned()));
            self.pull_talk.sending.contains_key(&slot)
        })
    }

    /// Grows with every send that starts, so that one that did not is told apart.
    pub(super) fn pull_talk_tries(&self) -> u64 {
        self.pull_talk.tries
    }

    /// Takes the slot; none while it is taken.
    fn talk_start(
        &mut self,
        slot: Slot,
        failed: &'static str,
        hint: &'static str,
    ) -> Option<Write> {
        let shown = self.shown_pull()?;
        let at = (shown.key.clone(), slot.clone());
        if self.pull_talk.sending.contains_key(&at) {
            return None;
        }
        self.pull_talk.tries += 1;
        let number = self.pull_talk.tries;
        self.pull_talk.sending.insert(at, number);
        self.notice = None;
        Some(Write {
            shown,
            slot,
            number,
            failed,
            hint,
            partly: None,
            doubts_summary: false,
            noted: None,
            pressed: None,
        })
    }

    /// Notes on the disk that these words go out: the app may be quit before the answer.
    fn note_going_out(&mut self, write: &mut Write, noted: Slot) {
        let at = (write.shown.key.clone(), noted.clone());
        write.noted = Some((noted, self.pull_talk.maybe.insert(at)));
        self.write_pull_drafts();
    }

    /// Taken, the words are in no doubt. A refusal says so of this try alone, and no answer of
    /// none.
    fn note_heard(&mut self, write: &Write, answer: &Result<Value, Refusal>) {
        let Some((noted, first)) = &write.noted else {
            return;
        };
        let cleared = match answer {
            Ok(_) => true,
            Err(refusal) => *first && (refusal.never_sent() || !pull_review::unsure(refusal)),
        };
        if cleared {
            let at = (write.shown.key.clone(), noted.clone());
            self.pull_talk.maybe.remove(&at);
        }
    }

    /// Whether the composer's comment may already be posted.
    #[must_use]
    pub fn pull_comment_doubted(&self) -> bool {
        !self.pull_reviewing() && self.sent_unheard(Slot::Composer)
    }

    /// The same of the composer's review.
    #[must_use]
    pub fn pull_send_doubted(&self) -> bool {
        self.pull_reviewing() && !self.pull_sending() && self.sent_unheard(Slot::Review)
    }

    /// The same of the reply whose field is open.
    #[must_use]
    pub fn pull_reply_doubted(&self) -> bool {
        let thread = self.pull_replying().map(str::to_owned);
        thread.is_some_and(|thread| self.sent_unheard(Slot::Thread(thread)))
    }

    fn sent_unheard(&self, slot: Slot) -> bool {
        self.talk_key().is_some_and(|key| {
            let at = (key, slot);
            !self.pull_talk.sending.contains_key(&at) && self.pull_talk.maybe.contains(&at)
        })
    }

    /// `done` runs once the host has taken it.
    fn talk_send(
        &mut self,
        write: Write,
        method: &'static str,
        payload: Value,
        done: impl FnOnce(&mut Self) + 'static,
    ) {
        let call = Call::change(method, payload).within(WITHIN);
        self.call(call, move |main, answer| {
            let at = (write.shown.key.clone(), write.slot.clone());
            if main.pull_talk.sending.get(&at) != Some(&write.number) {
                return;
            }
            main.pull_talk.sending.remove(&at);
            main.note_heard(&write, &answer);
            match answer {
                Ok(_) => {
                    done(main);
                    main.reread_pull(write.shown);
                }
                Err(refusal) => {
                    if let Some(newly) = &write.partly {
                        main.review_partly_failed(&refusal, &write, newly);
                    } else {
                        main.talk_failed(&refusal, write.shown.number, write.failed, write.hint);
                    }
                    // Also a refusal: it usually means the host has something new.
                    if !refusal.never_sent() {
                        main.reread_pull(write.shown);
                    }
                }
            }
        });
    }

    /// A host that posts a review's comments one by one refused it: some may be there.
    fn review_partly_failed(&mut self, refusal: &Refusal, write: &Write, newly: &[String]) {
        if refusal.never_sent() {
            self.trust_pull_held(&write.shown.key, newly);
            if write.doubts_summary {
                self.pull_talk.doubted.remove(&write.shown.key);
            }
            self.talk_failed(refusal, write.shown.number, write.failed, write.hint);
            return;
        }
        let words = refusal_words(refusal);
        let why = pull_review::readable_failure(&words, "The host refused the review.");
        let number = write.shown.number;
        // What was posted is judged by what is read from now on.
        self.pull_code.lines.looking.insert(write.shown.key.clone());
        self.notify(
            Notice::error("Part of the review may have been posted").text(format!(
                "#{number}: {why} Look at the pull request before sending again."
            )),
        );
    }

    fn talk_failed(&mut self, refusal: &Refusal, number: u64, failed: &str, hint: &str) {
        let words = refusal_words(refusal);
        let notice = if refusal.never_sent() {
            Notice::error(failed).text(format!("#{number}: {words} Nothing was sent."))
        } else if pull_review::unsure(refusal) {
            Notice::error("No answer came; it may have been done")
                .text(format!("#{number}: look at it before sending again."))
        } else {
            let why = pull_review::readable_failure(&words, hint);
            Notice::error(failed).text(format!("#{number}: {why}"))
        };
        self.notify(notice);
    }

    /// Sends the composer's words as the chosen one of its verdicts. `page`, `mode` and `head`
    /// are those of what was pressed: nothing goes where the screen has moved on.
    pub fn send_pull_review(&mut self, page: &str, mode: &str, head: Option<&str>) {
        if !self.talk_on(page) || self.pull_mode() != Some(mode) {
            return;
        }
        let Some(mode) = self.pull_mode() else { return };
        let body = self.pull_draft().text.clone();
        // A plain remark, or a review with its summary.
        let plain = !self.pull_reviewing();
        // Not a second review beside the approval at the top of the page.
        if !plain && self.pull_approving(page) {
            return;
        }
        // A plain remark takes no line comments with it.
        let held = if plain { &[][..] } else { self.pull_held() };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        if !pull_talk::can_send_review(mode, &body, held.len(), &detail.provider) {
            return;
        }
        // Comments of other commits go only after their own yes, and with the head it named.
        if !plain
            && (self.pull_review_held_back()
                || (!held.is_empty() && head != self.pull_review_head()))
        {
            return;
        }
        let one_by_one = comments::posts_one_by_one(&detail.provider);
        let comments: Vec<Value> = held.iter().map(Held::payload).collect();
        let sent: Vec<String> = held.iter().map(|one| one.id.clone()).collect();
        let head = head.map(str::to_owned);
        let (failed, hint) = if plain {
            (
                "Could not post the comment",
                "The host refused the comment.",
            )
        } else {
            (
                "The review could not be submitted",
                "The host refused the review. Your draft is still here to try again.",
            )
        };
        let Some(mut write) = self.talk_start(Slot::Composer, failed, hint) else {
            return;
        };
        self.spend_pull_yes(&write.shown.key);
        // The words go there one by one too: the summary as a note of its own.
        if !plain && one_by_one && (!sent.is_empty() || !body.trim().is_empty()) {
            write.partly = Some(self.doubt_pull_held(&write.shown.key, &sent));
            if !body.trim().is_empty() {
                write.doubts_summary = self.pull_talk.doubted.insert(write.shown.key.clone());
            }
            // On the disk before the answer: the app may be quit while it is on its way.
            self.write_pull_drafts();
        }
        let mut payload = write.shown.payload.clone();
        payload["body"] = body.trim().into();
        let method = if plain {
            COMMENT
        } else {
            payload["verdict"] = mode.into();
            payload["comments"] = Value::Array(comments);
            if let Some(head) = head {
                payload["expectedHeadSha"] = head.into();
            }
            REVIEW
        };
        if plain {
            self.note_going_out(&mut write, Slot::Composer);
        } else if write.partly.is_none() {
            // A review that goes comment by comment has a doubt of its own for each of them.
            self.note_going_out(&mut write, Slot::Review);
        }
        let key = write.shown.key.clone();
        self.talk_send(write, method, payload, move |main| {
            // What was typed since stays.
            let fields = if plain {
                &mut main.pull_talk.drafts
            } else {
                &mut main.pull_talk.summaries
            };
            if let Some(draft) = fields.get_mut(&key)
                && draft.text == body
            {
                draft.replace_text(String::new());
            }
            // Those the host has taken; one written since stays.
            if !sent.is_empty() {
                main.remove_pull_held(&key, &sent);
            }
            // What was opened at "Finish review" has done what it was opened for.
            if main.pull_talk.finishing.as_deref() == Some(key.as_str()) {
                main.close_pull_review();
            }
            if !plain {
                main.pull_talk.doubted.remove(&key);
                // After a verdict the composer is back at a comment.
                main.pull_talk.modes.remove(&key);
                main.notify(Notice::success(pull_talk::sent_words(mode)));
            }
        });
    }

    pub fn send_pull_reply(&mut self, page: &str, thread: &str) {
        if !self.talk_on(page) || self.pull_replying() != Some(thread) {
            return;
        }
        let thread = thread.to_owned();
        let body = self.pull_reply().text.clone();
        if body.trim().is_empty() {
            return;
        }
        let slot = Slot::Thread(thread.clone());
        let Some(mut write) =
            self.talk_start(slot, "Reply could not be posted", "The host refused it.")
        else {
            return;
        };
        let mut payload = write.shown.payload.clone();
        payload["threadId"] = thread.clone().into();
        payload["body"] = body.trim().into();
        self.note_going_out(&mut write, Slot::Thread(thread.clone()));
        let key = write.shown.key.clone();
        self.talk_send(write, REPLY, payload, move |main| {
            let at = (key.clone(), thread.clone());
            if let Some(draft) = main.pull_talk.replies.get_mut(&at)
                && draft.text == body
            {
                main.pull_talk.replies.remove(&at);
                if main.pull_talk.replying.get(&key) == Some(&thread) {
                    main.pull_talk.replying.remove(&key);
                }
            }
        });
    }

    pub fn resolve_pull_thread(&mut self, page: &str, thread: &str, resolved: bool) {
        if !self.talk_on(page) {
            return;
        }
        let slot = Slot::Thread(thread.to_owned());
        let failed = "The conversation could not be updated";
        let Some(write) = self.talk_start(slot, failed, "The host refused it.") else {
            return;
        };
        let mut payload = write.shown.payload.clone();
        payload["threadId"] = thread.into();
        payload["resolved"] = resolved.into();
        self.talk_send(write, RESOLVE, payload, |_| {});
    }

    /// What was read, with what was pressed since.
    #[must_use]
    pub fn pull_reactions(&self, subject: &str, read: &[Reaction]) -> Vec<Reaction> {
        let held = self
            .talk_key()
            .and_then(|key| self.pull_talk.pressed.get(&(key, subject.to_owned())));
        let Some(held) = held else {
            return read.to_vec();
        };
        let pressed: Vec<(&str, bool)> = held.iter().map(|one| (one.content, one.wanted)).collect();
        reactions::with_pressed(read, &pressed)
    }

    #[must_use]
    pub fn pull_reacting(&self) -> Option<&str> {
        let (page, menu) = self.pull_talk.reacting.as_ref()?;
        (self.talk_key().as_ref() == Some(page)).then_some(menu.as_str())
    }

    pub fn toggle_pull_reactions(&mut self, menu: &str) {
        let open = self.pull_reacting() == Some(menu);
        let page = self.talk_key().filter(|_| !open);
        self.pull_talk.reacting = page.map(|page| (page, menu.to_owned()));
    }

    pub fn close_pull_reactions(&mut self) {
        self.pull_talk.reacting = None;
    }

    pub fn react_to_pull(
        &mut self,
        page: &str,
        subject: &str,
        content: &'static str,
        wanted: bool,
    ) {
        self.pull_talk.reacting = None;
        if !self.talk_on(page) {
            return;
        }
        let Some(shown) = self.shown_pull() else {
            return;
        };
        self.pull_talk.tries += 1;
        let number = self.pull_talk.tries;
        let at = (shown.key.clone(), subject.to_owned());
        let held = self.pull_talk.pressed.entry(at.clone()).or_default();
        // As the web app: the last press counts, and the answer to an earlier one changes nothing.
        held.retain(|one| one.content != content);
        held.push(Pressed {
            content,
            wanted,
            number,
            saved: false,
        });
        let mut payload = shown.payload.clone();
        if !subject.is_empty() {
            payload["subjectId"] = subject.into();
        }
        payload["content"] = content.into();
        payload["reacted"] = wanted.into();
        let call = Call::change(REACT, payload).within(WITHIN);
        self.call(call, move |main, answer| {
            let Some(held) = main.pull_talk.pressed.get_mut(&at) else {
                return;
            };
            let Some(index) = held.iter().position(|one| one.number == number) else {
                return;
            };
            match answer {
                Ok(_) => {
                    held[index].saved = true;
                    if let Some(loaded) = main.pull_loaded(&at.0) {
                        loaded.react(&at.1, content, wanted);
                    }
                }
                Err(refusal) => {
                    held.remove(index);
                    let failed = "The reaction could not be saved";
                    main.talk_failed(&refusal, shown.number, failed, "The host refused it.");
                    if refusal.never_sent() {
                        return;
                    }
                }
            }
            main.reread_pull(shown);
        });
    }
}
