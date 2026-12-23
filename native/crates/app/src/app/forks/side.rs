//! A side chat or a subagent beside its thread: a tab of its own there, with a stream of its own
//! that is followed while it is shown (`SideThreadPane`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::connection::State as Connection;
use talia_native_client::forks::aside;
use talia_native_client::output::Detail;
use talia_native_client::preferences::Val;
use talia_native_client::send::Outgoing;
use talia_native_client::thread::agent::Stop;
use talia_native_client::thread::{Item, Kind, ThreadFold, ThreadView};
use talia_native_client::timeline::{Row, rows};
use talia_native_client::wire::ThreadItem;
use talia_native_client::{Action, Call, Follow, NOT_REACHED, News};
use talia_native_client::{commands, commits};

use crate::app::notices::Notice;
use crate::app::pasted::Place;
use crate::app::quotes::{links_to_chips, put, written};
use crate::app::right::Surface;
use crate::app::{Aside, Main, WHOLE};

mod ask;
mod delete;
mod steps;

pub use ask::Ask;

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
    /// The side chat whose pane has the keyboard.
    keyboard: Option<String>,
}

struct Making {
    parent: String,
    child: String,
    /// What its field starts with.
    words: String,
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
    /// What opened steps have, by item, with the state of the step it was asked in.
    steps: HashMap<String, (String, Arc<Detail>)>,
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
            steps: HashMap::new(),
            wrote: false,
            agent: false,
        }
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
                running: row.state.is_running(),
            })
            .collect();
        lines.sort_by_key(|line| !line.running);
        lines
    }

    /// What a row of a side chat draws besides what is in it. Forking is the thread's own.
    #[must_use]
    pub fn side_aside(&self, thread: &str, row: &Row) -> Aside {
        let mut aside = Aside::default();
        if let Row::Item(item) | Row::Member(item) | Row::Card { item, .. } = row {
            aside.events = self.told_events(item);
        }
        let (Row::Item(item) | Row::Member(item)) = row else {
            return aside;
        };
        match &item.kind {
            Kind::McpSignIn(asked) => aside.mcp = Some(self.mcp_card(asked)),
            Kind::Tool(_) if self.open.contains(&item.id) => {
                aside.details = vec![self.side_step(thread, &item.id)];
                aside.whole = { self.open.iter() }
                    .any(|key| key.strip_prefix(WHOLE) == Some(item.id.as_str()));
            }
            Kind::Approval(approval) if approval.waiting.pending => {
                aside.card = (self.cards.get(&approval.request))
                    .cloned()
                    .unwrap_or_default();
                if aside.card.diff {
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

    /// Opens the thread a row or a card of the shown one tells of: a subagent or side chat
    /// beside it, or in its place where the settings say "Main view"; anything else and the
    /// thread it hangs on always in its place (`onOpenRelatedThread`). With the other key down
    /// it is the other way round.
    pub fn open_related(&mut self, thread: &str) {
        let beside = self.thread_id().is_some_and(|current| {
            let parent =
                { self.view.shell.thread(current) }.and_then(|row| row.kin.parent.as_deref());
            let row = self.view.shell.thread(thread);
            current != thread
                && parent != Some(thread)
                && row.is_some_and(|row| row.kin.agent || row.kin.side_chat)
        });
        let main_view = (self.device()).is("sideThreadOpenTarget", Val::Text("main"));
        if !beside {
            self.open_thread(thread);
        } else if main_view == self.alternate_held {
            self.open_surface(Surface::Side(thread.to_owned()));
        } else {
            // Also a side chat, which `open_thread` puts beside its thread.
            self.chose_thread();
            self.open_alone(thread);
        }
    }

    /// The tab of `thread` shows a subagent.
    #[must_use]
    pub fn side_is_agent(&self, thread: &str) -> bool {
        match self.view.shell.thread(thread) {
            Some(row) => row.kin.agent,
            None => self.side_chat(thread).is_some_and(|chat| chat.agent),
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
            None
        }
    }

    /// Makes a side chat of the open thread, with `words` in its field. It opens as a tab once the
    /// list has it. Its id, unless none can be made.
    pub fn new_side_chat(&mut self, words: String) -> Option<String> {
        let parent = self.thread_id()?.to_owned();
        let barred = !self.side_chats_offered() || self.side_chat_unavailable().is_some();
        let under_way = { self.forks.side.making.as_ref() }.is_some_and(|made| !made.lost);
        if barred || under_way {
            return None;
        }
        let child = self.new_id("thread");
        let payload = json!({
            "type": "thread.fork", "createdBy": "user", "creationSource": "web",
            "sourceThreadId": parent, "targetThreadId": child,
            "sourcePoint": {"type": "latest_stable"}, "sideChat": true, "title": "Side chat",
        });
        self.notice = None;
        let from = parent.clone();
        self.forks.side.making = Some(Making {
            parent,
            child: child.clone(),
            words,
            launcher: self.right.launcher.clone(),
            answered: false,
            lost: false,
        });
        let asked = child.clone();
        self.call(Call::command(payload), move |main, answer| {
            let made = { main.forks.side.making.as_mut() }.filter(|made| made.child == asked);
            match (made, answer) {
                (Some(made), Ok(_)) => made.answered = true,
                // Only the answer was lost: it opens if the list gets it, and bars no other.
                (Some(made), Err(refusal))
                    if refusal.tag == NOT_REACHED && !refusal.never_sent() =>
                {
                    made.lost = true;
                    let words = format!(
                        "It is not known whether the side chat was started. {}",
                        refusal.text
                    );
                    main.say(Some(&from), words);
                }
                (Some(_), Err(refusal)) => {
                    main.forks.side.making = None;
                    let words = format!("Could not start a side chat. {}", refusal.text);
                    main.say(Some(&from), words);
                }
                (None, _) => {}
            }
        });
        Some(child)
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
        if let Some(made) = &mut self.forks.side.making {
            made.lost |= made.answered && !connected;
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
        self.forks.side.chats.insert(made.child.clone(), chat);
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

    #[must_use]
    pub fn side_revision(&self) -> u64 {
        self.forks.side.revision
    }

    pub fn side_field(&mut self, thread: &str) -> Option<&mut TextEdit> {
        Some(&mut self.forks.side.chats.get_mut(thread)?.field)
    }

    /// Something runs in it, which "Stop" ends.
    #[must_use]
    pub fn side_running(&self, thread: &str) -> bool {
        let listed = { self.view.shell.thread(thread) }.is_some_and(|row| row.state.is_running());
        listed || { self.side_chat(thread) }.is_some_and(|chat| {
            let mut rows = chat.rows.iter().rev();
            rows.any(|row| matches!(row, Row::Working { .. }))
        })
    }

    /// The field's text or caret changed: a pasted link becomes a chip, as in the thread's field.
    pub fn side_typed(&mut self, thread: &str) {
        if let Some(field) = self.side_field(thread) {
            links_to_chips(field);
        }
    }

    /// What was written goes: as a message, or as the answer while a question waits.
    pub fn send_side(&mut self, thread: &str) {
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
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let text = written(&chat.field).trim().to_owned();
        if text.is_empty() {
            return;
        }
        chat.field.replace_text(String::new());
        chat.wrote = true;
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
            leave_plan: row.as_ref().is_some_and(|row| row.plan_mode),
            context: self.with_thread_context(self.message_context(thread, &text), &text),
            text,
            model,
            access,
            ..Outgoing::default()
        };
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

    fn add_side_link(&mut self, link: &str) {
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

    /// A thread dropped on the message field of `into`, which may be another pane's.
    pub(crate) fn drop_thread(&mut self, into: Option<&str>, thread: &str) {
        match into.and_then(|into| self.pane_of(into)) {
            Some(pane) => {
                self.in_pane(pane, |main| main.add_to_chat(thread));
            }
            None => self.add_to_chat(thread),
        }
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
            records.extend(more.iter().cloned());
        }
        Some(context)
    }

    pub fn stop_side(&mut self, thread: &str) {
        let thread = thread.to_owned();
        self.act(Action::Stop { thread });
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
            self.side_items(thread)
                .any(|kind| matches!(kind, Kind::Approval(approval) if approval.request == request))
        };
        self.forks.side.chats.keys().find(asks).cloned()
    }

    /// A message that did not arrive goes back into the field of its side chat.
    pub(crate) fn put_back_side(&mut self, thread: &str, text: &str) -> bool {
        let Some(field) = self.side_field(thread) else {
            return false;
        };
        let both = if field.text.is_empty() {
            text.to_owned()
        } else {
            format!("{text}\n\n{}", written(field))
        };
        put(field, &both);
        true
    }

    /// The side chat that is shown in this pane, or would be with the panel open.
    pub(crate) fn side_shown(&self) -> Option<&str> {
        // A thread beside a workflow's run is read as a side chat is, and no panel is in sight.
        self.workflow_beside_thread()
            .or_else(|| match self.surface() {
                Some(Surface::Side(thread)) => Some(thread.as_str()),
                _ => None,
            })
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
        shown.extend(beside.map(|thread| (self.pane(), thread)));
        self.close_side_apps();
        let following = &mut self.forks.side.following;
        let is_shown = |thread: &String| shown.iter().any(|(_, one)| one == thread);
        let left: Vec<u64> = following
            .extract_if(|thread, _| !is_shown(thread))
            .map(|(_, number)| number)
            .collect();
        if !left.is_empty() {
            // Out of sight, a key is not left in the clear.
            self.hide_keys();
        }
        for number in left {
            self.unfollow(number);
        }
        for (pane, thread) in shown {
            if !self.forks.side.following.contains_key(&thread) {
                self.follow_side(thread.clone());
            }
            self.in_pane(pane, |main| main.side_rows(&thread));
        }
        // A side chat's cards are answered where it is shown; one that went takes what was typed.
        self.every_pane(|main| {
            if main.held().is_some() {
                main.keep_cards();
            }
        });
    }

    /// The rows of a side chat, with what is open in its pane.
    fn side_rows(&mut self, thread: &str) {
        self.settle_side_ask(thread);
        let asks = { self.view.shell.thread(thread) }
            .is_some_and(|row| row.state == talia_native_client::shell::ThreadState::NeedsInput);
        let agent = self.side_is_agent(thread);
        if let Some(chat) = self.forks.side.chats.get_mut(thread) {
            chat.agent = agent;
        }
        let Some(chat) = self.forks.side.chats.get(thread) else {
            return;
        };
        let view = chat.view.as_ref();
        let rows = view.map_or_else(Vec::new, |view| rows(view, &self.open, asks));
        let state = &mut self.forks.side;
        if let Some(chat) = state.chats.get_mut(thread) {
            chat.rows = rows;
            state.revision += 1;
        }
        self.ask_side_steps(thread);
    }

    fn follow_side(&mut self, thread: String) {
        let chats = &mut self.forks.side.chats;
        let chat = chats
            .entry(thread.clone())
            .or_insert_with(|| Chat::new(&thread));
        chat.fold = ThreadFold::new(thread.as_str());
        let payload = json!({
            "threadId": thread, "requestCompletionMarker": true, "acceptTextDeltas": true,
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
        self.reask_written();
        // What waits in the side chat ends a full screen.
        self.sync_full();
    }
}

/// False when the stream has a gap that a new one mends.
fn apply(fold: &mut ThreadFold, values: Vec<Value>) -> bool {
    for value in values {
        let applied = serde_json::from_value::<ThreadItem>(value)
            .map_err(|error| error.to_string())
            .and_then(|item| fold.apply(item).map_err(|gap| gap.0));
        if let Err(reason) = applied {
            if fold.sequence().is_some() {
                return false;
            }
            fold.set_problem(format!("This side chat cannot be read: {reason}"));
        }
    }
    true
}
