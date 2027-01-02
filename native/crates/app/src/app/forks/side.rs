//! A side chat or a subagent beside its thread: a tab of its own there, with a stream of its own
//! that is followed while it is shown (`SideThreadPane`).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{TextEdit, Tx};
use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::doing;
use talia_native_client::forks::aside;
use talia_native_client::output::Detail;
use talia_native_client::preferences::Val;
use talia_native_client::send::Outgoing;
use talia_native_client::shell::is_subagent_id;
use talia_native_client::side;
use talia_native_client::thread::agent::Stop;
use talia_native_client::thread::{Item, Kind, ThreadFold, ThreadView};
use talia_native_client::timeline::{Calls, Folds, Row, meta_last, rows_folded};
use talia_native_client::wire::ThreadItem;
use talia_native_client::{Action, Call, Follow, NOT_REACHED, News, Refusal};
use talia_native_client::{commands, commits};

use crate::app::asked::under;
use crate::app::notices::Notice;
use crate::app::pages::Page;
use crate::app::pasted::Place;
use crate::app::quotes::{in_words, put, written};
use crate::app::right::Surface;
use crate::app::to_do::BEFORE_IT;
use crate::app::turns::QueueEdit;
use crate::app::{Aside, Main, PaneId, WHOLE, navigate};
use crate::forks_view::{SIDE_FIELD, SIDE_PANE};

mod ask;
mod command;
mod delete;
mod keep;
mod steps;

pub use ask::Ask;
use command::First;

#[derive(Default)]
pub struct State {
    /// By thread. Kept when its tab goes, for what is typed in it.
    chats: HashMap<String, Chat>,
    /// The streams that are followed, one for each side chat on the screen: their numbers.
    following: HashMap<String, u64>,
    /// How often rows were made, for what keeps them.
    revision: u64,
    /// The side chat that is being made, until the list has it.
    making: Option<Making>,
    /// The side chat whose pane asks whether to delete it.
    deleting: Option<String>,
    /// Those whose delete is under way.
    going: HashSet<String>,
    /// The side chat that the keyboard is for ([`Main::note_side_keyboard`]).
    keyboard: Option<String>,
}

struct Making {
    parent: String,
    child: String,
    /// What its field starts with.
    words: String,
    /// What it is sent once it is there.
    first: Option<First>,
    /// The new tab it was chosen in.
    launcher: Option<String>,
    /// The server has said yes.
    answered: bool,
    /// The connection went after that: another can be made, while this one may still come.
    lost: bool,
}

pub struct Chat {
    fold: ThreadFold,
    /// What was read last; it stays while the stream is asked again.
    view: Option<ThreadView>,
    pub rows: Vec<Row>,
    pub field: TextEdit,
    /// The question that waits, while one does.
    ask: Option<Ask>,
    /// The queued message that is written anew in the field. A question that comes meanwhile takes
    /// the field from it, and gives it back.
    pub(in crate::app) edit: Option<QueueEdit>,
    /// What is in sight of it, and the find in it.
    pub navigate: navigate::State,
    /// What opened steps have, by item, with the state of the step it was asked in.
    steps: HashMap<String, (String, Arc<Detail>)>,
    /// The commands whose output is followed while their rows are open.
    printing: HashMap<String, steps::Followed>,
    /// A message has been sent from this pane, whether or not the server shows it yet.
    wrote: bool,
    /// It is a subagent and no side chat, kept for a thread that has left the list.
    agent: bool,
}

impl Chat {
    /// The thread a row of the side chat is one of, where that is another one.
    pub(crate) fn source(&self, item: &str) -> Option<&str> {
        let view = self.view.as_ref()?;
        view.origins.inherited.get(item).map(String::as_str)
    }

    fn new(thread: &str) -> Self {
        Self {
            fold: ThreadFold::new(thread),
            view: None,
            rows: Vec::new(),
            field: TextEdit::new(""),
            ask: None,
            edit: None,
            navigate: navigate::State::default(),
            steps: HashMap::new(),
            printing: HashMap::new(),
            wrote: false,
            agent: false,
        }
    }

    /// What is written in the field, or was before a question took it: a message, or a queued one
    /// that is edited.
    pub(in crate::app) fn words(&self) -> String {
        match &self.ask {
            Some(ask) => ask.kept.clone(),
            None => written(&self.field),
        }
    }

    /// The words of its own message where the field holds something else: a queued message that is
    /// edited, or an answer.
    fn words_aside(&self) -> Option<&str> {
        let edited = self.edit.as_ref().map(|edit| &*edit.aside);
        edited.or_else(|| Some(&*self.ask.as_ref()?.kept))
    }

    fn words_aside_mut(&mut self) -> Option<&mut String> {
        let edited = self.edit.as_mut().map(|edit| &mut edit.aside);
        edited.or_else(|| Some(&mut self.ask.as_mut()?.kept))
    }

    /// Changes its own message, wherever that is.
    fn in_own_words(&mut self, change: impl FnOnce(&mut TextEdit)) {
        match self.words_aside_mut() {
            Some(words) => in_words(words, change),
            None => change(&mut self.field),
        }
    }

    /// Puts words that were typed for something else under its own message.
    fn add_under(&mut self, typed: &str) {
        self.in_own_words(|field| put(field, &under(&written(field), typed)));
    }

    /// What it holds, once that is here.
    pub(crate) fn view(&self) -> Option<&ThreadView> {
        self.view.as_ref()
    }

    /// Why there is nothing to read, if so.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.view.as_ref()?.problem.as_deref()
    }

    /// Its messages were read, so that a problem stands beside them.
    #[must_use]
    pub fn loaded(&self) -> bool {
        self.view.as_ref().is_some_and(|view| view.loaded)
    }
}

/// A side chat of the open thread, as the card lists it.
pub struct SideLine {
    pub thread: String,
    pub title: String,
    pub model: String,
    pub running: bool,
}

impl Main {
    /// The side chats of the open thread, those at work first.
    #[must_use]
    pub fn side_chats(&self) -> Vec<SideLine> {
        let Some(current) = self.thread_id() else {
            return Vec::new();
        };
        let mut lines: Vec<SideLine> = (self.view.shell.threads.iter())
            .filter(|row| row.kin.side_chat && row.kin.parent.as_deref() == Some(current))
            .map(|row| SideLine {
                thread: row.id.clone(),
                title: row.title.clone(),
                model: row.model.clone(),
                running: row.is_running(),
            })
            .collect();
        lines.sort_by_key(|line| !line.running);
        lines
    }

    /// What a row of a side chat draws besides what is in it. Forking is the thread's own.
    #[must_use]
    pub fn side_aside(&self, thread: &str, row: &Row) -> Aside {
        let mut aside = Aside::default();
        if let Row::Item(item) | Row::Member(item) | Row::Live { item, .. } = row {
            aside.reads = self.reads(item);
        }
        if let Row::Item(item) | Row::Member(item) | Row::Card { item, .. } = row {
            aside.events = self.told_events(item, Some(thread));
        }
        let (Row::Item(item) | Row::Member(item)) = row else {
            return aside;
        };
        match &item.kind {
            Kind::User { switch, .. } => aside.switch = self.switched(switch.as_deref()),
            Kind::McpSignIn(_) | Kind::Notice { .. } => aside.mcp = self.mcp_of(item),
            Kind::Agent(_) | Kind::Wake(_) => aside.agent = self.agent_told(item),
            Kind::Tool(_) | Kind::Reasoning { .. } if self.open.contains(&item.id) => {
                aside.details = vec![self.side_step(thread, &item.id)];
                aside.away = self.is_away();
                aside.whole = { self.open.iter() }
                    .any(|key| key.strip_prefix(WHOLE) == Some(item.id.as_str()));
            }
            Kind::Approval(approval) if approval.waiting.pending => {
                aside.decided = self.is_decided(&approval.request);
                aside.card = (self.cards.get(&approval.request))
                    .cloned()
                    .unwrap_or_default();
                if aside.card.diff {
                    aside.away = self.is_away();
                    let files = approval.files.iter();
                    aside.details = files
                        .map(|file| self.side_step(thread, &file.item))
                        .collect();
                }
            }
            _ => {}
        }
        aside
    }

    /// What the side chat `thread` holds, for a scene that has no server.
    pub(crate) fn hold_side_view(&mut self, thread: &str, view: ThreadView) {
        let chats = &mut self.forks.side.chats;
        let chat = chats
            .entry(thread.to_owned())
            .or_insert_with(|| Chat::new(thread));
        chat.view = Some(view);
        self.refold_side();
    }

    pub fn open_side_chat(&mut self, thread: &str) {
        self.open_surface(Surface::Side(thread.to_owned()));
    }

    /// Whether `thread` is one that opens beside the open one: a subagent or side chat, and not
    /// the thread the open one hangs on.
    pub(in crate::app) fn stands_beside(&self, thread: &str) -> bool {
        self.thread_id().is_some_and(|current| {
            let parent =
                { self.view.shell.thread(current) }.and_then(|row| row.kin.parent.as_deref());
            let row = self.view.shell.thread(thread);
            current != thread
                && parent != Some(thread)
                && row.map_or_else(
                    || is_subagent_id(thread),
                    |row| row.kin.agent || row.kin.side_chat,
                )
        })
    }

    /// Opens the thread a row or a card of the shown one tells of: a subagent or side chat
    /// beside it, or in its place where the settings say "Main view"; anything else and the
    /// thread it hangs on always in its place (`onOpenRelatedThread`). With the other key down
    /// it is the other way round.
    pub fn open_related(&mut self, thread: &str) {
        let beside = self.stands_beside(thread);
        let main_view = (self.device()).is("sideThreadOpenTarget", Val::Text("main"));
        if !beside {
            self.open_thread(thread);
        } else if main_view == self.alternate_held {
            self.open_surface(Surface::Side(thread.to_owned()));
        } else {
            // Also a side chat, which `open_thread` puts beside its thread.
            self.chose_thread(thread);
            self.open_alone(thread);
        }
    }

    /// Opens a subagent that a row or a card names. One the list no longer has opens beside too,
    /// where its tab says whether it is gone: the open thread stays.
    pub fn open_subagent(&mut self, thread: &str) {
        self.close_background_work();
        let open = self.thread_id();
        let known = self.view.shell.thread(thread).is_some() || is_subagent_id(thread);
        if known || open.is_none_or(|open| open == thread) {
            return self.open_related(thread);
        }
        self.side_made(thread);
        if let Some(chat) = self.forks.side.chats.get_mut(thread) {
            chat.agent = true;
        }
        self.open_surface(Surface::Side(thread.to_owned()));
    }

    /// The threads that stand beside others on the screen.
    pub(in crate::app) fn shown_beside(&self) -> impl Iterator<Item = String> + '_ {
        self.forks.side.following.keys().cloned()
    }

    /// The tab of `thread` shows a subagent.
    #[must_use]
    pub fn side_is_agent(&self, thread: &str) -> bool {
        match self.view.shell.thread(thread) {
            Some(row) => row.kin.agent,
            None => is_subagent_id(thread) || self.side_chat(thread).is_some_and(|chat| chat.agent),
        }
    }

    /// The server has side chats, and there is a thread to start one from.
    #[must_use]
    pub fn side_chats_offered(&self) -> bool {
        let config = self.server_config();
        config.value()["environment"]["capabilities"]["sideChats"] == true
            && self.thread_id().is_some()
    }

    /// Why none can be started from the open thread just now.
    #[must_use]
    pub fn side_chat_unavailable(&self) -> Option<&'static str> {
        let id = self.thread_id()?;
        let Some(row) = self.view.shell.thread(id) else {
            return Some("Side chats start after the first message.");
        };
        if row.kin.side_chat {
            Some("Side chats cannot start side chats.")
        } else if row.kin.agent {
            Some("Subagent threads cannot start side chats.")
        } else {
            self.side_waits_for_worktree()
        }
    }

    /// Makes a side chat of the open thread, with `words` in its field. It opens as a tab once the
    /// list has it. Its id, unless none can be made.
    pub fn new_side_chat(&mut self, words: String) -> Option<String> {
        let barred = !self.side_chats_offered() || self.side_chat_unavailable().is_some();
        if barred || self.side_under_way() {
            return None;
        }
        self.make_side(words, None, String::new())
    }

    /// Takes the message of a side chat that is being made, with its thread.
    fn side_unmade(&mut self) -> Option<(String, First)> {
        let made = self.forks.side.making.as_mut()?;
        Some((made.parent.clone(), made.first.take()?))
    }

    fn side_under_way(&self) -> bool {
        { self.forks.side.making.as_ref() }.is_some_and(|made| !made.lost)
    }

    /// `typed` is what stood in the message field, for one that was asked for there.
    fn make_side(&mut self, words: String, first: Option<First>, typed: String) -> Option<String> {
        let parent = self.thread_id()?.to_owned();
        let child = self.new_id("thread");
        let payload = json!({
            "type": "thread.fork", "createdBy": "user", "creationSource": "web",
            "sourceThreadId": parent, "targetThreadId": child,
            "sourcePoint": {"type": "latest_stable"}, "sideChat": true, "title": "Side chat",
        });
        self.notice = None;
        self.forks.side.making = Some(Making {
            parent,
            child: child.clone(),
            words,
            first,
            launcher: self.right.launcher.clone(),
            answered: false,
            lost: false,
        });
        let asked = child.clone();
        self.call(Call::command(payload), move |main, answer| {
            main.side_answered(&asked, answer.map(|_| ()), &typed);
        });
        Some(child)
    }

    fn side_answered(&mut self, asked: &str, answer: Result<(), Refusal>, typed: &str) {
        let made = { self.forks.side.making.as_mut() }.filter(|made| made.child == asked);
        let Some(made) = made else { return };
        let parent = made.parent.clone();
        let (first, said) = match answer {
            Ok(()) => {
                made.answered = true;
                return;
            }
            // Only the answer was lost: it opens if the list gets it, and bars no other.
            Err(refusal) if refusal.tag == NOT_REACHED && !refusal.never_sent() => {
                made.lost = true;
                let said = "It is not known whether the side chat was started.";
                (made.first.take(), format!("{said} {}", refusal.text))
            }
            Err(refusal) => {
                let made = self.forks.side.making.take();
                let said = format!("Could not start a side chat. {}", refusal.text);
                (made.and_then(|made| made.first), said)
            }
        };
        // What was typed for it comes back, and goes nowhere by itself.
        if first.is_some() && !typed.is_empty() {
            self.side_give_back(&parent, first);
        }
        self.say(Some(&parent), said);
    }

    /// "Ask in side chat" on a selection: a new side chat with the quote in its field, unsent. Its
    /// id.
    pub fn ask_in_side_chat(&mut self) -> Option<String> {
        let quote = self.citable().filter(|quote| !quote.too_long())?;
        let words = format!("{} ", quote.link());
        self.new_side_chat(words)
    }

    /// The side chat that was made opens beside its thread, once the list has it.
    fn open_made(&mut self) {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let mut unreached = None;
        if let Some(made) = &mut self.forks.side.making {
            made.lost |= made.answered && !connected;
            if made.lost {
                let first = made.first.take();
                unreached = first.map(|first| (made.parent.clone(), first));
            }
        }
        if let Some((parent, first)) = unreached {
            self.side_give_back(&parent, Some(first));
            let said = "The side chat was created, but it did not reach this client.";
            self.say_in(Some(&parent), said.to_owned());
        }
        let made = self.forks.side.making.as_ref();
        if !made.is_some_and(|made| self.view.shell.thread(&made.child).is_some()) {
            return;
        }
        let Some(made) = self.forks.side.making.take() else {
            return;
        };
        // Its first message goes with the model and access chosen for its thread's next one.
        self.field.carry_choice(&made.parent, &made.child);
        let mut chat = Chat::new(&made.child);
        put(&mut chat.field, &made.words);
        chat.wrote = made.first.is_some();
        self.forks.side.chats.insert(made.child.clone(), chat);
        if let Some(first) = made.first {
            self.side_send_first(&made.parent, &made.child, first);
        }
        let launcher = made.launcher.as_deref();
        self.surface_made(&made.parent, &Surface::Side(made.child), launcher);
    }

    /// The thread a side chat hangs on, if it is one and that thread is there.
    pub(crate) fn side_parent(&self, thread: &str) -> Option<String> {
        let row = self.view.shell.thread(thread)?;
        let parent = row.kin.parent.as_deref().filter(|_| row.kin.side_chat)?;
        self.view.shell.thread(parent).map(|row| row.id.clone())
    }

    #[must_use]
    pub fn side_chat(&self, thread: &str) -> Option<&Chat> {
        self.forks.side.chats.get(thread)
    }

    /// It is not there any more: deleted, or its server says that it has none of this name.
    #[must_use]
    pub(crate) fn side_is_gone(&self, thread: &str) -> bool {
        let shell = &self.view.shell;
        // The list leaves some out: then only the thread itself says that it is gone.
        let refused = (self.side_chat(thread))
            .and_then(Chat::view)
            .is_some_and(ThreadView::is_gone);
        let unlisted = shell.loaded && !self.may_be_left_out(thread);
        shell.thread(thread).is_none() && (unlisted || refused)
    }

    pub(crate) fn side_navigate(&mut self, thread: &str) -> Option<&mut navigate::State> {
        Some(&mut self.forks.side.chats.get_mut(thread)?.navigate)
    }

    #[must_use]
    pub fn side_revision(&self) -> u64 {
        self.forks.side.revision
    }

    pub fn side_field(&mut self, thread: &str) -> Option<&mut TextEdit> {
        Some(&mut self.forks.side.chats.get_mut(thread)?.field)
    }

    /// Its own words while the field holds an answer to a question, or a queued message.
    pub(in crate::app) fn side_words_aside(&self, thread: &str) -> Option<&str> {
        self.side_chat(thread)?.words_aside()
    }

    /// Where the edit of a message that is queued in it is kept.
    pub(in crate::app) fn side_edit(&mut self, thread: &str) -> Option<&mut Option<QueueEdit>> {
        Some(&mut self.forks.side.chats.get_mut(thread)?.edit)
    }

    /// All of them, by thread.
    pub(in crate::app) fn side_fields(&self) -> impl Iterator<Item = (&String, &Chat)> {
        self.forks.side.chats.iter()
    }

    /// Writes `words` into the field, or where they wait while a question has it.
    pub(in crate::app) fn set_side_words(&mut self, thread: &str, words: &str) {
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        if let Some(ask) = &mut chat.ask {
            words.clone_into(&mut ask.kept);
            return;
        }
        put(&mut chat.field, words);
        self.chips_in_side(thread, true);
    }

    /// Changes its own words, wherever they are.
    pub(in crate::app) fn in_side_words(
        &mut self,
        thread: &str,
        change: impl FnOnce(&mut TextEdit),
    ) {
        if let Some(chat) = self.forks.side.chats.get_mut(thread) {
            chat.in_own_words(change);
        }
    }

    /// Something runs in it, which "Stop" ends.
    #[must_use]
    pub fn side_running(&self, thread: &str) -> bool {
        let listed = { self.view.shell.thread(thread) }.is_some_and(|row| row.is_running());
        listed || { self.side_chat(thread) }.is_some_and(|chat| {
            // Before the server has the turn there is nothing to stop. It may be at one that somebody
            // else began.
            let runs = { chat.view.as_ref() }.is_some_and(|view| doing::running(view).is_some());
            let begins = !runs && self.begins_since(thread).is_some();
            let mut rows = chat.rows.iter().rev();
            !begins && rows.any(|row| matches!(row, Row::Working { .. }))
        })
    }

    /// The field's text or caret changed: a pasted link becomes a chip, as in the thread's field.
    pub fn side_typed(&mut self, thread: &str) {
        self.chips_in_side(thread, false);
        self.follow_chips(thread);
    }

    /// What was written goes: as a message, as the answer while a question waits, or into the queued
    /// message that is edited.
    pub fn send_side(&mut self, thread: &str) {
        self.send_side_as(thread, self.follow_up_queues_of(Some(thread), false));
    }

    /// `queue` has the message wait for the running turn to end.
    pub fn send_side_as(&mut self, thread: &str, queue: bool) {
        // Nothing goes while a pasted key waits.
        if let Some(why) = self.keys_block_at(&Place::side(thread)) {
            self.notify(Notice::error(why));
            return;
        }
        if self.side_asked(thread).is_some() {
            self.side_advance(thread);
            return;
        }
        // A side chat that is being deleted takes no message; the words stay.
        if self.side_deleting(thread) {
            return;
        }
        if self.editing_queued_of(Some(thread)).is_some() {
            self.save_queued_edit(Some(thread));
            return;
        }
        let attached = !self.pictures_for(thread).is_empty() || !self.files_for(thread).is_empty();
        // A message waits until the server has its files.
        self.renew_files_of(thread);
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let text = written(&chat.field).trim().to_owned();
        if text.is_empty() && !attached || !self.files_ready_of(thread) {
            return;
        }
        if side::parse(&text).is_some() {
            let why = if self.side_is_agent(thread) {
                "Subagent threads cannot start side chats."
            } else {
                "Side chats cannot start side chats."
            };
            self.notify(Notice::error(format!("Side chat not started. {why}")));
            return;
        }
        // Its words stay until the one before is with the server.
        if self.would_overtake(thread) {
            self.notify(Notice::warning("Not sent").text(BEFORE_IT));
            return;
        }
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        chat.field.replace_text(String::new());
        chat.wrote = true;
        self.came_back.remove(thread);
        self.forget_doubt(thread);
        self.forget_gone_draft(thread);
        let waiting: Vec<String> = (self.side_items(thread))
            .filter_map(|kind| match kind {
                Kind::Approval(approval) if approval.waiting.pending => {
                    Some(approval.request.clone())
                }
                _ => None,
            })
            .collect();
        // As for the thread itself: writing instead of allowing declines.
        for request in waiting {
            self.decide(&request, talia_native_client::requests::Decision::Decline);
        }
        let row = self.view.shell.thread(thread).cloned();
        let (model, access) = self.take_changes(row.as_deref());
        let message = Outgoing {
            id: self.new_id("command"),
            leave_plan: row.as_ref().is_some_and(|row| row.plan_mode),
            context: self.with_thread_context(self.message_context(thread, &text), &text),
            text,
            queue: queue || self.takes_none_yet(thread),
            follows: self.goes_into_turn(thread),
            pictures: self.field.take(thread),
            files: self.take_files(thread),
            model,
            access,
            ..Outgoing::default()
        };
        // Kept on disk until the server has it.
        self.sending(thread, &message);
        self.show_sent(thread, &message);
        let thread = thread.to_owned();
        self.act(Action::Send { thread, message });
    }

    /// It has been written to, so that there is something of it to bring back.
    #[must_use]
    pub fn side_written(&self, thread: &str) -> bool {
        self.side_items(thread)
            .any(|kind| matches!(kind, Kind::User { .. }))
    }

    /// "Add to chat": the side chat goes with the next message of the thread it is beside, as a
    /// chip.
    pub fn add_to_chat(&mut self, side: &str) {
        let Some(row) = self.view.shell.thread(side) else {
            return;
        };
        let link = aside::link(&row.title, side);
        let Some(parent) = self.thread_id().map(str::to_owned) else {
            return;
        };
        self.in_message_of(&parent, |main| main.add_side_link(&link));
    }

    pub(crate) fn add_side_link(&mut self, link: &str) {
        let words = self.own_draft_words();
        // One chip for a thread, however often it is added.
        if words.contains(link) {
            return;
        }
        let space = if words.is_empty() || words.ends_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        let words = format!("{words}{space}{link} ");
        self.in_own_draft(|draft| crate::app::quotes::put(draft, &words));
        self.say_kept_aside();
    }

    /// A thread dropped on the message field of a pane.
    pub(crate) fn drop_thread(&mut self, into: PaneId, thread: &str) {
        self.in_pane(into, |main| main.add_to_chat(thread));
    }

    /// `context` with the records of the thread chips in `words` after those it has.
    pub(crate) fn with_thread_context(&self, context: Option<Value>, words: &str) -> Option<Value> {
        let known = self.view.shell.threads.iter().map(|row| row.id.as_str());
        let threads = aside::context(words, &self.quotes.environment, known);
        let (Some(mut context), Some(threads)) = (context.clone(), threads.clone()) else {
            return context.or(threads);
        };
        if let (Some(records), Some(more)) = (
            context["records"].as_array_mut(),
            threads["records"].as_array(),
        ) {
            // A thread that moved has a record of the machine it is on now: one for a chip.
            let held = |one: &Value| {
                records
                    .iter()
                    .any(|held| held["contextId"] == one["contextId"])
            };
            let more: Vec<Value> = more.iter().filter(|one| !held(one)).cloned().collect();
            records.extend(more);
        }
        Some(context)
    }

    pub fn stop_side(&mut self, thread: &str) {
        let run = self.side_run(thread).map(str::to_owned);
        let now = self.time_noted();
        self.press_stop(thread.to_owned(), run, now, |main, why| {
            main.notify(Notice::error(why));
        });
    }

    /// `thread.stop` with the keyboard in the side chat: what its button does. A second press for
    /// the same turn does nothing, as in the thread, and none does without a connection. False where
    /// nothing runs.
    pub(in crate::app) fn stop_side_by_key(&mut self, thread: &str) -> bool {
        let running = self.side_running(thread);
        let waits = self.stop_waits(thread, self.side_run(thread), self.time_noted());
        if running && self.is_connected() && !waits {
            self.stop_side(thread);
        }
        running
    }

    fn side_run(&self, thread: &str) -> Option<&str> {
        let view = self.side_chat(thread)?.view()?;
        doing::running(view).map(|run| run.id.as_str())
    }

    /// Stops one subagent: its run is told, and a thread of its own is stopped with it.
    pub fn stop_subagent(&mut self, thread: &str, id: &str, stop: &Stop) {
        let command = self.new_id("command");
        let told = commands::stop_subagent(&command, &stop.parent, &stop.run, id);
        let own = stop.own;
        self.call(Call::command(told), move |main, answer| {
            // Where the server runs it, stopping its thread says what happened.
            if let Err(refusal) = answer
                && !own
            {
                let why = commits::refusal_words(&refusal);
                main.notify(Notice::error("Could not stop subagent").text(why));
            }
        });
        if own {
            self.stop_side(thread);
        }
    }

    /// The items whose cards this pane can answer: its conversation's, or the side chat's. `None`
    /// while that is not there, which says nothing about a card.
    pub(crate) fn card_items(&self) -> Option<impl Iterator<Item = &Arc<Item>>> {
        let items = match self.surface() {
            Some(Surface::Side(side)) => &self.side_chat(side)?.view.as_ref()?.items[..],
            Some(_) => &[],
            None => &self.thread()?.items[..],
        };
        Some(items.iter())
    }

    pub(crate) fn side_items(&self, thread: &str) -> impl Iterator<Item = &Kind> {
        let view = self.side_chat(thread).and_then(|chat| chat.view.as_ref());
        view.into_iter()
            .flat_map(|view| view.items.iter().map(|item| &item.kind))
    }

    /// What is in all of them.
    pub(crate) fn every_side_item(&self) -> impl Iterator<Item = &Kind> {
        let chats = self.forks.side.chats.keys();
        chats.flat_map(|thread| self.side_items(thread))
    }

    /// The approvals that wait in side chats.
    pub(crate) fn side_approvals(&self) -> impl Iterator<Item = String> {
        let chats = self.forks.side.chats.keys();
        chats
            .flat_map(|thread| self.side_items(thread))
            .filter_map(|kind| match kind {
                Kind::Approval(approval) if approval.waiting.pending => {
                    Some(approval.request.clone())
                }
                _ => None,
            })
    }

    /// The side chat that asks for this approval.
    pub(crate) fn side_asking(&self, request: &str) -> Option<String> {
        let asks = |thread: &&String| {
            self.side_items(thread).any(|kind| {
                matches!(kind, Kind::Approval(approval)
                    if approval.request == request && approval.waiting.pending)
            })
        };
        self.forks.side.chats.keys().find(asks).cloned()
    }

    /// Words that did not arrive go back among the side chat's own, wherever those are.
    pub(crate) fn put_back_side(&mut self, thread: &str, text: &str) -> bool {
        let there = self.side_chat(thread).is_some();
        self.in_side_words(thread, |field| {
            let both = match written(field).as_str() {
                "" => text.to_owned(),
                since => format!("{text}\n\n{since}"),
            };
            put(field, &both);
        });
        there
    }

    /// The side chat that is shown in this pane, or would be with the panel open.
    pub(crate) fn side_shown(&self) -> Option<&str> {
        // A thread beside a workflow's run is read as a side chat is, in the pane with that page.
        if self.tab_page() == Some(Page::Workflows) {
            return self.workflow_beside_thread();
        }
        match self.surface() {
            Some(Surface::Side(thread)) => Some(thread.as_str()),
            _ => None,
        }
    }

    /// What this pane reads beside a thread, by the name that its conversation has on the screen
    /// (`line_stays::Spot::thread`): a side chat, or a thread of another machine.
    fn beside_read(&self) -> Option<String> {
        match self.surface() {
            Some(Surface::Linked {
                machine, thread, ..
            }) => Some(talia_native_client::linked::prefix(machine, thread)),
            _ => self.side_shown().map(str::to_owned),
        }
    }

    /// The places of the panes that read `thread` beside a thread.
    pub(crate) fn places_beside(&self, thread: &str) -> Vec<String> {
        let shown = self.of_all_panes(|main| {
            let reads = main.beside_read().is_some_and(|one| one == thread);
            reads.then(|| main.place().to_owned())
        });
        shown.into_iter().flatten().collect()
    }

    /// The keyboard has come to this pane by itself, as by Tab, and may be in a field of a side
    /// chat that another pane shows too. That one had the field until now, and has let go of it:
    /// without this, the field that the keyboard is in would be drawn as one that is left.
    pub(crate) fn side_caret_came(&mut self, tx: &Tx) {
        let Some(thread) = self.side_shown().map(str::to_owned) else {
            return;
        };
        let pane = self.pane_key();
        let Some(path) = tx.focused_path().filter(|_| tx.focus_within(&pane)) else {
            return;
        };
        let has = |key: &str| path.split('/').any(|part| part == key);
        if !has(&format!("{SIDE_PANE}{thread}")) {
            return;
        }
        if has(crate::navigate_view::FIELD) {
            if let Some(find) = self.find_mut(Some(&thread)) {
                find.query.focused = true;
            }
        } else if has(&format!("{SIDE_FIELD}{thread}"))
            && let Some(chat) = self.forks.side.chats.get_mut(&thread)
        {
            chat.field.focused = true;
        }
    }

    /// Whether some pane shows `thread` as a side chat.
    pub(crate) fn shows_side(&self, thread: &str) -> bool {
        self.of_all_panes(|main| main.side_shown() == Some(thread))
            .contains(&true)
    }

    /// Whether the side chat `thread` of this pane is in the one with the keyboard too, which then
    /// has what there is only once of it: the caret, and the way to what is found.
    pub(crate) fn side_goes_on_elsewhere(&self, pane: PaneId, thread: &str) -> bool {
        let front = self.keyboard_pane();
        let there = |main: &Self| main.side_shown() == Some(thread);
        pane != front && self.with_pane(front, there) == Some(true)
    }

    /// A field of the side chat `thread` as this pane draws it. Two that both say they have the
    /// keyboard take it from each other, and neither gets what is typed.
    pub(crate) fn side_field_drawn<'a>(
        &self,
        thread: &str,
        field: &'a TextEdit,
    ) -> Cow<'a, TextEdit> {
        if !field.focused || !self.side_goes_on_elsewhere(self.pane(), thread) {
            return Cow::Borrowed(field);
        }
        let mut field = field.clone();
        field.focused = false;
        Cow::Owned(field)
    }

    /// Follows the side chats that are shown, and makes their rows.
    pub(crate) fn refold_side(&mut self) {
        self.open_made();
        let shown = self.of_all_panes(|main| match main.surface() {
            Some(Surface::Side(thread)) => Some((main.pane(), thread.clone())),
            _ => None,
        });
        let mut shown: Vec<_> = shown.into_iter().flatten().collect();
        // A thread beside a workflow's run is read as a side chat is, on a page over the panes.
        let beside = self.workflow_beside_thread().map(str::to_owned);
        shown.extend(self.page_pane(Page::Workflows).zip(beside));
        self.close_side_apps();
        let following = &mut self.forks.side.following;
        let is_shown = |thread: &String| shown.iter().any(|(_, one)| one == thread);
        let comes = shown.iter().any(|(_, one)| !following.contains_key(one));
        let (gone, left): (Vec<String>, Vec<u64>) =
            following.extract_if(|thread, _| !is_shown(thread)).unzip();
        let changed = comes || !gone.is_empty();
        for thread in gone {
            self.stop_side_printing(&thread);
            self.navigate_side_left(&thread);
        }
        if !left.is_empty() {
            // Out of sight, a key is not left in the clear.
            self.hide_keys();
        }
        for number in left {
            self.unfollow(number);
        }
        for (pane, thread) in &shown {
            if !self.forks.side.following.contains_key(thread) {
                self.follow_side(thread.clone());
            }
            self.in_pane(*pane, |main| {
                main.side_rows(thread);
                // Another pane has it once it went to a tab, and none of its pictures.
                main.load_pictures();
            });
        }
        // A hit may be in a fold, which opens and comes by here again.
        for (pane, thread) in &shown {
            self.in_pane(*pane, |main| main.navigate_side(thread));
        }
        // A side chat's cards are answered where it is shown; one that went takes what was typed.
        self.every_pane(|main| {
            if main.held().is_some() {
                main.keep_cards();
            }
        });
        // What it asks goes from the pill to the panel, or back.
        if changed {
            self.each_pane(Self::settle_requests);
        }
        let read = self.of_all_panes(Self::beside_read);
        let read: Vec<String> = read.into_iter().flatten().collect();
        self.lines.keep_shown(&read);
        // A linked thread in a tab is read as long as it is shown, as these are.
        self.refold_linked();
    }

    /// What is in the side chats that were read.
    pub(crate) fn side_views(&self) -> impl Iterator<Item = &ThreadView> {
        (self.forks.side.chats.values()).filter_map(|chat| chat.view.as_ref())
    }

    /// The rows of all side chats and subagents that were read.
    pub(in crate::app) fn every_side_row(&self) -> impl Iterator<Item = &Row> {
        self.forks.side.chats.values().flat_map(|chat| &chat.rows)
    }

    /// The rows of a side chat, with what is open in its pane.
    fn side_rows(&mut self, thread: &str) {
        self.settle_side_ask(thread);
        self.watch_queued_edit(Some(thread));
        let asks = { self.view.shell.thread(thread) }
            .is_some_and(|row| row.state == talia_native_client::shell::ThreadState::NeedsInput);
        let agent = self.side_is_agent(thread);
        if let Some(chat) = self.forks.side.chats.get_mut(thread) {
            chat.agent = agent;
        }
        let Some(chat) = self.forks.side.chats.get(thread) else {
            return;
        };
        if let Some(view) = chat.view.clone() {
            self.settle_sent(&view);
        }
        let view = { self.forks.side.chats.get(thread) }.and_then(|chat| chat.view.as_ref());
        let folds = Folds::beside(self.device());
        let mut rows = view.map_or_else(Vec::new, |view| {
            let asking = HashSet::new();
            let mut rows = rows_folded(view, &self.open, asks, &asking, Calls::All, folds);
            meta_last(&mut rows, view);
            self.count_from_key(view, &mut rows);
            rows
        });
        rows.extend(self.sent_rows(thread));
        // There is no pill here: the line under the message says that it works, from the key on.
        let connected = self.is_connected();
        let says = { rows.iter() }.any(|row| matches!(row, Row::Working { .. }));
        if let Some(since) = self.begins_since(thread).filter(|_| !says) {
            rows.push(Row::Working {
                preview: None,
                // Without a connection nobody knows how long it has: the line stays where it is.
                since: connected.then_some(since),
                paused: None,
                compacting: false,
                warnings: Vec::new(),
                history: None,
            });
        }
        let state = &mut self.forks.side;
        if let Some(chat) = state.chats.get_mut(thread) {
            chat.rows = rows;
            state.revision += 1;
        }
        self.follow_links();
        self.ask_side_steps(thread);
    }

    /// There is something to hold what the pane of `thread` shows and what is typed in it.
    fn side_made(&mut self, thread: &str) {
        if !self.forks.side.chats.contains_key(thread) {
            let chat = Chat::new(thread);
            self.forks.side.chats.insert(thread.to_owned(), chat);
            self.side_take_draft(thread);
        }
    }

    fn follow_side(&mut self, thread: String) {
        // Closing its tab goes by what the session may do, so that has to be known by then.
        self.ask_what_is_allowed();
        self.side_made(&thread);
        let chats = &mut self.forks.side.chats;
        let chat = chats
            .entry(thread.clone())
            .or_insert_with(|| Chat::new(&thread));
        chat.fold = ThreadFold::new(thread.as_str());
        let payload = json!({
            "threadId": thread, "requestCompletionMarker": true, "acceptTextDeltas": true,
            // The rest of a long thought is asked for when its row is opened.
            "acceptCompactItemBodies": true,
        });
        let follow = Follow::retrying("orchestration.subscribeThread", payload);
        let heard = thread.clone();
        let number = self.follow(follow, move |main, news| main.side_news(&heard, news));
        self.forks.side.following.insert(thread, number);
    }

    fn side_news(&mut self, thread: &str, news: News) {
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        match news {
            News::Again => chat.fold = ThreadFold::new(thread),
            News::Values(values) => {
                if !apply(&mut chat.fold, values) {
                    // Something is missing: ask again from the start.
                    if let Some(number) = self.forks.side.following.remove(thread) {
                        self.unfollow(number);
                    }
                    self.refold_side();
                    return;
                }
                let view = chat.fold.view();
                if view.loaded || view.problem.is_some() {
                    chat.view = Some(view);
                }
            }
            News::Ended(refusal) => {
                if let Some(refusal) = refusal {
                    // What was read stays on the screen, also until it is read again.
                    if let Some(view) = &mut chat.view {
                        view.problem = Some(refusal.text);
                    } else {
                        chat.fold.set_problem(refusal.text);
                        chat.view = Some(chat.fold.view());
                    }
                }
            }
        }
        self.refold_side();
        // The pane that shows it knows which files it names.
        self.every_pane(|main| {
            main.reask_written(false);
        });
        self.load_pictures();
        // What waits in the side chat ends a full screen.
        self.sync_full();
    }
}

/// False when the stream has a gap that a new one mends.
pub(crate) fn apply(fold: &mut ThreadFold, values: Vec<Value>) -> bool {
    for value in values {
        let applied = serde_json::from_value::<ThreadItem>(value)
            .map_err(|error| error.to_string())
            .and_then(|item| fold.apply(item).map_err(|gap| gap.0));
        if let Err(reason) = applied {
            if fold.sequence().is_some() {
                return false;
            }
            fold.set_problem(format!("This thread cannot be read: {reason}"));
        }
    }
    true
}
