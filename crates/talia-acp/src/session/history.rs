//! What an agent repeats of an old session, for the snapshot of a thread.

use serde_json::json;
use talia_model::*;

use super::emit::{Names, record};
use crate::prompt::strip_instructions;

struct Entry {
    role: &'static str,
    id: Option<String>,
    text: String,
    at: Timestamp,
}

#[derive(Default)]
pub(super) struct History {
    entries: Vec<Entry>,
    /// The next text without an id begins a message.
    paused: bool,
}

impl History {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Something else than text came between.
    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn append(&mut self, role: &'static str, id: Option<&str>, text: &str, at: Timestamp) {
        let paused = std::mem::take(&mut self.paused);
        if let Some(last) = self.entries.last_mut()
            && last.role == role
            && match (&last.id, id) {
                (Some(last), Some(id)) => last == id,
                _ => !paused,
            }
        {
            last.text.push_str(text);
            return;
        }
        let id = id.map(str::to_owned);
        self.entries.push(Entry {
            role,
            id,
            text: text.to_owned(),
            at,
        });
    }

    /// Puts a whole message of version 2 in the place of what its id said.
    pub fn replace(&mut self, role: &'static str, id: &str, text: &str, at: Timestamp) {
        self.paused = false;
        let known = |entry: &&mut Entry| entry.role == role && entry.id.as_deref() == Some(id);
        match self.entries.iter_mut().find(known) {
            Some(entry) => text.clone_into(&mut entry.text),
            None => self.entries.push(Entry {
                role,
                id: Some(id.to_owned()),
                text: text.to_owned(),
                at,
            }),
        }
    }

    /// The messages, oldest first.
    pub fn messages(&self, names: &Names, session: &str, thread: &ThreadId) -> Vec<Message> {
        let mut messages = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            let user = entry.role == "user";
            let text = if user {
                strip_instructions(&entry.text)
            } else {
                &entry.text
            };
            if talia_prims::js::trim(text).is_empty() {
                continue;
            }
            let native = match &entry.id {
                Some(id) => format!("{session}:history:{}:message:{id}", entry.role),
                None => format!("{session}:history:{}:{index}", entry.role),
            };
            let message = record(
                &names.driver,
                json!({
                    "createdBy": if user { "user" } else { "agent" },
                    "creationSource": "provider",
                    "id": names.message(&native),
                    "threadId": thread,
                    "runId": null,
                    "nodeId": null,
                    "role": entry.role,
                    "text": text,
                    "attachments": [],
                    "streaming": false,
                    "createdAt": entry.at,
                    "updatedAt": entry.at,
                }),
            );
            messages.extend(message.ok());
        }
        messages
    }
}
