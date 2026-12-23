//! A side chat beside its thread: a tab of the right panel, with a stream of its own that is
//! followed while it is shown (`SideThreadPane`).

use std::collections::HashMap;

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{Kind, ThreadFold, ThreadView};
use talia_native_client::timeline::{Row, rows};
use talia_native_client::wire::ThreadItem;
use talia_native_client::{Action, Follow, News};

use crate::app::right::Surface;
use crate::app::{Aside, Main};

#[derive(Default)]
pub struct State {
    /// By thread. Kept when its tab goes, for what is typed in it.
    chats: HashMap<String, Chat>,
    /// The stream that is followed: its number and the side chat.
    following: Option<(u64, String)>,
    /// How often rows were made, for what keeps them.
    revision: u64,
}

pub struct Chat {
    fold: ThreadFold,
    /// What was read last; it stays while the stream is asked again.
    view: Option<ThreadView>,
    pub rows: Vec<Row>,
    pub field: TextEdit,
}

impl Chat {
    fn new(thread: &str) -> Self {
        Self {
            fold: ThreadFold::new(thread),
            view: None,
            rows: Vec::new(),
            field: TextEdit::new(""),
        }
    }

    /// Why there is nothing to read, if so.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.view.as_ref()?.problem.as_deref()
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

    /// What a row of a side chat draws besides what is in it. Forking and what a tool's row would
    /// have to ask the server for are the thread's own.
    #[must_use]
    pub fn side_aside(&self, row: &Row) -> Aside {
        let mut aside = Aside::default();
        if let Row::Item(item) | Row::Member(item) = row
            && let Kind::Approval(approval) = &item.kind
            && approval.waiting.pending
        {
            aside.card = (self.cards.get(&approval.request))
                .cloned()
                .unwrap_or_default();
        }
        aside
    }

    pub fn open_side_chat(&mut self, thread: &str) {
        self.open_surface(Surface::Side(thread.to_owned()));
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
        listed
            || { self.side_chat(thread) }.is_some_and(|chat| {
                let mut rows = chat.rows.iter().rev();
                rows.any(|row| matches!(row, Row::Working { .. }))
            })
    }

    pub fn send_side(&mut self, thread: &str) {
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let text = chat.field.text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        chat.field.replace_text(String::new());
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
        let message = Outgoing {
            text,
            ..Outgoing::default()
        };
        let thread = thread.to_owned();
        self.act(Action::Send { thread, message });
    }

    pub fn stop_side(&mut self, thread: &str) {
        let thread = thread.to_owned();
        self.act(Action::Stop { thread });
    }

    fn side_items(&self, thread: &str) -> impl Iterator<Item = &Kind> {
        let view = self.side_chat(thread).and_then(|chat| chat.view.as_ref());
        view.into_iter()
            .flat_map(|view| view.items.iter().map(|item| &item.kind))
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
            format!("{text}\n\n{}", field.text)
        };
        field.replace_text(both);
        true
    }

    /// Follows the side chat that is shown, and makes its rows.
    pub(crate) fn refold_side(&mut self) {
        let shown = match self.surface() {
            Some(Surface::Side(thread)) => Some(thread.clone()),
            _ => None,
        };
        let followed = { self.forks.side.following.as_ref() }.map(|(_, thread)| thread.clone());
        if followed != shown {
            if let Some((number, _)) = self.forks.side.following.take() {
                self.unfollow(number);
            }
            if let Some(thread) = &shown {
                self.follow_side(thread.clone());
            }
        }
        let Some(thread) = shown else { return };
        let asks = { self.view.shell.thread(&thread) }
            .is_some_and(|row| row.state == talia_native_client::shell::ThreadState::NeedsInput);
        let state = &mut self.forks.side;
        let Some(chat) = state.chats.get_mut(&thread) else {
            return;
        };
        let view = chat.view.as_ref();
        chat.rows = view.map_or_else(Vec::new, |view| rows(view, &self.open, asks));
        state.revision += 1;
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
        let follow = Follow::always("orchestration.subscribeThread", payload);
        let heard = thread.clone();
        let number = self.follow(follow, move |main, news| main.side_news(&heard, news));
        self.forks.side.following = Some((number, thread));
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
                    if let Some((number, _)) = self.forks.side.following.take() {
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
                    chat.fold.set_problem(refusal.text);
                    chat.view = Some(chat.fold.view());
                }
            }
        }
        self.refold_side();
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
