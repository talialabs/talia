//! What an opened step of a side chat has to ask the server for: its output or its diff. The
//! client asks for these by itself only for the open thread.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::Call;
use talia_native_client::output::Detail;
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;

use crate::app::Main;

impl Main {
    /// Asks for what the open rows of a side chat need and do not have yet.
    pub(super) fn ask_side_steps(&mut self, thread: &str) {
        let Some(chat) = self.forks.side.chats.get(thread) else {
            return;
        };
        let mut wanted = Vec::new();
        for row in &chat.rows {
            let (Row::Item(item) | Row::Member(item)) = row else {
                continue;
            };
            match &item.kind {
                Kind::Tool(_) if self.open.contains(&item.id) => {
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
        for (item, state) in wanted {
            self.ask_side_step(thread, item, state);
        }
    }

    fn ask_side_step(&mut self, thread: &str, item: String, state: String) {
        let Some(chat) = self.forks.side.chats.get_mut(thread) else {
            return;
        };
        let before = { chat.steps.get(&item) }.map(|(_, detail)| Arc::clone(detail));
        let waiting = before.unwrap_or_else(|| Arc::new(Detail::loading()));
        chat.steps.insert(item.clone(), (state, waiting));
        let payload = json!({"threadId": thread, "itemId": item});
        let of = thread.to_owned();
        let call = Call::read("orchestration.getTurnItem", payload);
        self.call(call, move |main, answer| {
            let Some(chat) = main.forks.side.chats.get_mut(&of) else {
                return;
            };
            if let Some((_, detail)) = chat.steps.get_mut(&item) {
                *detail = Arc::new(match answer {
                    Ok(answer) => Detail::answered(answer),
                    Err(refusal) => Detail::failed(refusal.text),
                });
                main.refold_side();
            }
        });
    }

    /// What is known of a step, for its row.
    pub(crate) fn side_step(&self, thread: &str, item: &str) -> Option<Arc<Detail>> {
        let chat = self.side_chat(thread)?;
        chat.steps.get(item).map(|(_, detail)| Arc::clone(detail))
    }
}
