//! What an opened step of a side chat has to ask the server for: its output or its diff. The
//! client asks for these by itself only for the open thread. A command's output is followed while
//! its row is open, as the client does there, where the server can do that.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::output::{Detail, Printing};
use talia_native_client::thread::{Kind, ToolKind};
use talia_native_client::timeline::Row;
use talia_native_client::{Call, Follow, NOT_REACHED, News, Refusal, STALLED};

use crate::app::Main;
use crate::app::linked::{AGAIN, forget_failed};

/// A command's output as it grows.
#[derive(Default)]
pub(super) struct Followed {
    /// The stream under way; none once the output is all there.
    number: Option<u64>,
    printed: Printing,
}

impl Main {
    /// Asks for what the open rows of a side chat need and do not have yet.
    pub(super) fn ask_side_steps(&mut self, thread: &str) {
        let Some(chat) = self.forks.side.chats.get(thread) else {
            return;
        };
        let config = self.server_config().value();
        let follows = config["environment"]["capabilities"]["commandOutputStreaming"] == true;
        let mut wanted = Vec::new();
        let mut commands = Vec::new();
        for row in &chat.rows {
            let (Row::Item(item) | Row::Member(item)) = row else {
                continue;
            };
            match &item.kind {
                Kind::Tool(tool)
                    if follows
                        && tool.kind == ToolKind::Command
                        && self.open.contains(&item.id) =>
                {
                    commands.push(item.id.clone());
                }
                // Nothing is missing of a thought that came whole.
                Kind::Tool(_) | Kind::Reasoning { cut: true, .. }
                    if self.open.contains(&item.id) =>
                {
                    // Asked once more when the step ends.
                    let state = format!("{:?} {:?}", item.status, item.completed);
                    wanted.push((item.id.clone(), state));
                }
                Kind::Approval(approval)
                    if self
                        .cards
                        .get(&approval.request)
                        .is_some_and(|card| card.diff) =>
                {
                    let files = approval.files.iter();
                    wanted.extend(files.map(|file| (file.item.clone(), String::new())));
                }
                _ => {}
            }
        }
        wanted.retain(|(item, state)| {
            { chat.steps.get(item) }.is_none_or(|(known, _)| known != state)
        });
        // A row that was closed has nothing more to say.
        let closed: Vec<String> = (chat.printing.keys())
            .filter(|item| !commands.contains(item))
            .cloned()
            .collect();
        commands.retain(|item| !chat.printing.contains_key(item));
        for item in closed {
            self.stop_printing(thread, &item);
        }
        for item in commands {
            self.follow_printing(thread, item);
        }
        for (item, state) in wanted {
            self.ask_side_step(thread, item, state, true);
        }
    }

    fn follow_printing(&mut self, thread: &str, item: String) {
        let payload = json!({"threadId": thread, "itemId": item});
        let follow = Follow::retrying("orchestration.subscribeCommandOutput", payload);
        let (of, heard) = (thread.to_owned(), item.clone());
        let number = self.follow(follow, move |main, news| {
            main.printing_news(&of, &heard, news);
        });
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let before = { chat.steps.get(&item) }.map(|(_, detail)| detail);
        let waiting = (String::new(), Detail::asking(before));
        chat.steps.insert(item.clone(), waiting);
        let followed = Followed {
            number: Some(number),
            ..Followed::default()
        };
        chat.printing.insert(item, followed);
    }

    fn printing_news(&mut self, thread: &str, item: &str, news: News) {
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let Some((followed, (_, detail))) =
            { chat.printing.get_mut(item) }.zip(chat.steps.get_mut(item))
        else {
            return;
        };
        match news {
            News::Again => followed.printed = Printing::default(),
            News::Values(values) => match followed.printed.add(&values) {
                Some(printed) => *detail = Arc::new(printed),
                None => return,
            },
            News::Ended(Some(why)) if why.tag == STALLED => return,
            News::Ended(why) => {
                followed.number = None;
                match why {
                    // What was printed until then stays.
                    Some(why) if detail.output.text.is_empty() => {
                        *detail = Arc::new(Detail::failed(why.text));
                    }
                    _ => {
                        *detail = Arc::new(detail.ended());
                    }
                }
            }
        }
        self.refold_side();
    }

    fn stop_printing(&mut self, thread: &str, item: &str) {
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        chat.steps.remove(item);
        if let Some(number) = { chat.printing.remove(item) }.and_then(|one| one.number) {
            self.unfollow(number);
        }
    }

    /// The pane of a side chat went: what it followed is let go.
    pub(super) fn stop_side_printing(&mut self, thread: &str) {
        let items = { self.forks.side.chats.get(thread) }
            .map_or_else(Vec::new, |chat| chat.printing.keys().cloned().collect());
        for item in items {
            self.stop_printing(thread, &item);
        }
    }

    /// Whether this refusal is of a request from before the connection there is now. The client
    /// gives up what has waited too long, as while the computer slept, only after it has told of
    /// the new connection: `steps_reconnected` is over by then.
    pub(in crate::app) fn lost_before_this_connection(
        &self,
        answer: &Result<Value, Refusal>,
    ) -> bool {
        self.is_connected() && { answer.as_ref().err() }
            .is_some_and(|refusal| refusal.tag == NOT_REACHED)
    }

    /// `once_more`: it may be asked again by itself, should it turn out to be lost.
    fn ask_side_step(&mut self, thread: &str, item: String, state: String, once_more: bool) {
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let waiting = Detail::asking({ chat.steps.get(&item) }.map(|(_, detail)| detail));
        chat.steps.insert(item.clone(), (state.clone(), waiting));
        let payload = json!({"threadId": thread, "itemId": item});
        let of = thread.to_owned();
        let call = Call::read("orchestration.getTurnItem", payload);
        self.call(call, move |main, answer| {
            let lost = once_more && main.lost_before_this_connection(&answer);
            let Some(chat) = main.forks.side.chats.get_mut(&of) else {
                return;
            };
            if lost && { chat.steps.get(&item) }.is_some_and(|(asked, _)| *asked == state) {
                main.ask_side_step(&of, item, state, false);
                return;
            }
            if let Some((_, detail)) = chat.steps.get_mut(&item) {
                *detail = Arc::new(match answer {
                    Ok(answer) => Detail::answered(answer),
                    Err(refusal) => Detail::failed(refusal.text),
                });
                main.refold_side();
            }
        });
    }

    /// "Retry" of an open step: of this thread's, of a side chat's (`beside`), or of a linked
    /// thread's, whose items are known by their names.
    pub(crate) fn retry_detail(&mut self, beside: Option<&str>, item: &str) {
        let Some(thread) = beside else {
            return self.act_details(item.to_owned(), true);
        };
        if self.retry_linked_step(item) {
            return;
        }
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        if let Some((state, detail)) = chat.steps.get_mut(item)
            && detail.has_failed()
            && !detail.again
        {
            AGAIN.clone_into(state);
            // Its stream has ended: a command is followed anew.
            chat.printing.remove(item);
            self.refold_side();
        }
    }

    /// Whether the open step has "Retry" now (`late.rs`).
    pub(crate) fn offers_retry(&self, beside: Option<&str>, item: &str) -> bool {
        let detail = match beside {
            None => self.own_detail(item).cloned(),
            Some(thread) => { self.linked_step(item) }.or_else(|| self.side_step(thread, item)),
        };
        !self.is_away() && detail.is_some_and(|detail| detail.has_failed())
    }

    /// The connection is back: what failed in side chats and linked threads is asked for again, as
    /// the client does for the threads it has itself.
    pub(in crate::app) fn steps_reconnected(&mut self) {
        for chat in self.forks.side.chats.values_mut() {
            if forget_failed(&mut chat.steps) {
                let steps = &chat.steps;
                chat.printing
                    .retain(|item, _| steps.get(item).is_none_or(|(state, _)| state != AGAIN));
            }
        }
        self.linked_steps_reconnected();
        self.child_steps_reconnected();
    }

    /// What is known of a step, for its row.
    pub(crate) fn side_step(&self, thread: &str, item: &str) -> Option<Arc<Detail>> {
        let chat = self.side_chat(thread)?;
        chat.steps.get(item).map(|(_, detail)| Arc::clone(detail))
    }
}
