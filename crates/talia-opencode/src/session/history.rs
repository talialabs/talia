//! Undo and fork: both take a copy of OpenCode's session that ends before the
//! turn to forget (`rollbackThread`, `forkThread`, `forkAtBoundary`,
//! `adapter.ts`). Nothing is taken from the session itself.

use std::collections::HashSet;

use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{ForkThread, RollbackTarget, RollbackThread, ThreadSnapshot};

use super::compaction::{COMPACTED_FROM, fork_content, snapshot};
use super::records::time;
use super::threads::ThreadError;
use super::{Shared, record};
use crate::permissions;

/// Where a message a turn began with is: the session and its messages.
struct Boundary {
    session: String,
    messages: Vec<Value>,
    at: usize,
}

/// The session a compacted copy was made from, how many of its messages the
/// copy stands for, and what they held: the last such mark in the messages.
fn compacted_from(messages: &[Value]) -> Option<(String, usize, String)> {
    let parts = messages
        .iter()
        .flat_map(|message| message["parts"].as_array().into_iter().flatten());
    let mark = parts
        .filter(|part| part["type"] == "text" && part["synthetic"] == true)
        .filter_map(|part| part["metadata"].get(COMPACTED_FROM))
        .next_back()?;
    let count = usize::try_from(mark["count"].as_i64()?).ok()?;
    let session = mark["id"].as_str()?.to_owned();
    let taken = mark["snapshot"].as_str()?.to_owned();
    (count > 0).then_some((session, count, taken))
}

/// Why history could not be changed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum HistoryError {
    #[error(transparent)]
    Thread(#[from] ThreadError),
    #[error("{0}")]
    Refused(String),
}

impl From<crate::client::ClientError> for HistoryError {
    fn from(error: crate::client::ClientError) -> Self {
        Self::Thread(error.into())
    }
}

impl From<talia_provider::AdapterError> for HistoryError {
    fn from(error: talia_provider::AdapterError) -> Self {
        Self::Thread(error.into())
    }
}

fn refused(why: impl Into<String>) -> HistoryError {
    HistoryError::Refused(why.into())
}

/// The first message of OpenCode's that a turn after `selected` began with
/// (`openCodeBoundaryAfterProviderTurn`).
fn boundary_after<'a>(turns: &'a [ProviderTurn], selected: &ProviderTurnId) -> Option<&'a str> {
    let last = turns.iter().find(|turn| turn.id == *selected)?.ordinal;
    let mut after: Vec<&ProviderTurn> = turns.iter().filter(|turn| turn.ordinal > last).collect();
    after.sort_by_key(|turn| turn.ordinal);
    after.iter().find_map(|turn| {
        let native = turn.native_turn_ref.as_ref()?;
        native.native_id.as_ref().map(|id| id.as_str())
    })
}

impl Shared {
    /// Whether a turn runs on a session of OpenCode.
    fn runs(&self, native: &str) -> bool {
        let state = self.lock();
        state
            .threads
            .get(native)
            .is_some_and(|it| it.turn.is_some())
    }

    async fn messages_of(&self, native: &str) -> Result<Vec<Value>, HistoryError> {
        let listed = self
            .client
            .get(&format!("/session/{native}/message"))
            .await?;
        match listed {
            Value::Array(messages) => Ok(messages),
            _ => Err(ThreadError::Empty("session.messages").into()),
        }
    }

    /// A turn from before the thread moved to a compacted copy names a message
    /// of the session the copy was made from. That session still holds it,
    /// uncompacted, so a rewind or a fork is taken there
    /// (`findBoundarySession`).
    async fn find_boundary(
        &self,
        native: &str,
        messages: Vec<Value>,
        boundary: &str,
    ) -> Result<Option<Boundary>, HistoryError> {
        let mut current = (native.to_owned(), messages);
        let mut seen = HashSet::new();
        while seen.insert(current.0.clone()) {
            let messages = &current.1;
            let found = messages
                .iter()
                .position(|entry| entry["info"]["id"] == boundary);
            if let Some(at) = found {
                let (session, messages) = current;
                return Ok(Some(Boundary {
                    session,
                    messages,
                    at,
                }));
            }
            let Some((id, count, taken)) = compacted_from(messages) else {
                return Ok(None);
            };
            // Another client can continue the old session, but an edit of its
            // history would silently change what a rewind restores.
            let mut prefix = self.messages_of(&id).await?;
            prefix.truncate(count);
            if prefix.len() != count || snapshot(&prefix) != taken {
                return Ok(None);
            }
            current = (id, prefix);
        }
        Ok(None)
    }

    /// A copy of the session that ends before the message `boundary`, or of
    /// all of it. `rewound` are the session's messages when the copy takes its
    /// place: it must then hold just those before the boundary.
    async fn fork_at(
        &self,
        native: &str,
        boundary: Option<&str>,
        rewound: Option<&[Value]>,
    ) -> Result<Value, HistoryError> {
        let found = match boundary {
            None => None,
            Some(boundary) => {
                let messages = match rewound {
                    Some(messages) => messages.to_vec(),
                    None => self.messages_of(native).await?,
                };
                let found = self.find_boundary(native, messages, boundary).await?;
                Some(found.ok_or_else(|| {
                    refused("The OpenCode fork or rewind boundary is no longer available.")
                })?)
            }
        };
        let body = match boundary {
            Some(boundary) => json!({"messageID": boundary}),
            None => json!({}),
        };
        let from = found.as_ref().map_or(native, |found| &found.session);
        let path = format!("/session/{from}/fork");
        let fork = self.client.post(&path, Some(&body)).await?;
        let Some(id) = fork["id"].as_str() else {
            return Err(ThreadError::Empty("session.fork").into());
        };
        // The session may have changed between the look and the copy.
        if let Some(found) = &found
            && (rewound.is_some() || found.session != native)
        {
            let kept = self.messages_of(id).await?;
            let other = found.session != native
                && fork_content(&kept) != fork_content(&found.messages[..found.at]);
            if kept.len() != found.at || other {
                return Err(refused(
                    "OpenCode did not preserve the requested fork or rewind boundary.",
                ));
            }
        }
        Ok(fork)
    }

    pub(super) async fn roll_back(
        &self,
        input: &RollbackThread,
    ) -> Result<ThreadSnapshot, HistoryError> {
        let native = self.native_id(&input.provider_thread)?;
        if self.runs(&native) {
            return Err(refused(format!(
                "Cannot roll back OpenCode thread {} while a turn is active",
                input.provider_thread.id
            )));
        }
        let messages = self.messages_of(&native).await?;
        let boundary = match &input.target {
            RollbackTarget::ThreadStart { .. } => messages
                .iter()
                .find(|entry| entry["info"]["role"] == "user")
                .and_then(|entry| entry["info"]["id"].as_str()),
            RollbackTarget::Turn { turn, .. } => boundary_after(&input.turns, &turn.id),
        };
        let mut retained = input.provider_thread.clone();
        if let Some(boundary) = boundary {
            let fork = self
                .fork_at(&native, Some(boundary), Some(&messages))
                .await?;
            let id = fork["id"].as_str().unwrap_or_default().to_owned();
            // The copy takes the session's place, and needs its rules.
            let disabled = self.disabled_skills(retained.app_thread_id.as_ref());
            let permission = permissions::rules(&self.policy, self.attachments(), &disabled);
            let body = json!({"permission": permission});
            self.client.patch(&format!("/session/{id}"), &body).await?;
            retained.native_thread_ref = Some(record(
                self.driver(),
                json!({"driver": self.driver(), "nativeId": id, "strength": "strong"}),
            )?);
            let permission = Value::Array(permission);
            self.lock()
                .register(&id, retained.clone(), Some(&permission));
        }
        let mut snapshot = self.snapshot(&retained).await?;
        snapshot.provider_thread.native_conversation_head_ref = match &input.target {
            RollbackTarget::Turn { turn, .. } => turn.native_turn_ref.clone(),
            RollbackTarget::ThreadStart { .. } => None,
        };
        Ok(snapshot)
    }

    pub(super) async fn fork(&self, input: &ForkThread) -> Result<ProviderThread, HistoryError> {
        let source = self.native_id(&input.source)?;
        if self.runs(&source) {
            return Err(refused(format!(
                "Cannot fork OpenCode thread {} while a turn is active",
                input.source.id
            )));
        }
        let boundary = match &input.turn {
            None => None,
            Some(selected) => {
                if !input.source_turns.iter().any(|turn| turn.id == *selected) {
                    return Err(refused(format!(
                        "OpenCode fork boundary turn {selected} was not found"
                    )));
                }
                boundary_after(&input.source_turns, selected)
            }
        };
        let fork = self.fork_at(&source, boundary, None).await?;
        let Some(native) = fork["id"].as_str() else {
            return Err(ThreadError::Empty("session.fork").into());
        };
        let now = self.instance.host.env.now();
        let mut forked_from = json!({"providerThreadId": input.source.id});
        if let Some(turn) = &input.turn {
            forked_from["providerTurnId"] = json!(turn);
        }
        let thread: ProviderThread = record(
            self.driver(),
            json!({
                "id": derive::provider_thread(self.driver(), None, native),
                "driver": self.driver(),
                "providerInstanceId": self.instance.id,
                "providerSessionId": self.session_id,
                "appThreadId": input.target_thread,
                "ownerNodeId": input.owner_node,
                "nativeThreadRef": {"driver": self.driver(), "nativeId": native, "strength": "strong"},
                "nativeConversationHeadRef": null,
                "status": "idle",
                "firstRunOrdinal": null,
                "lastRunOrdinal": null,
                "handoffIds": [],
                "forkedFrom": forked_from,
                "createdAt": time(&fork["time"]["created"], now),
                "updatedAt": time(&fork["time"]["updated"], now),
            }),
        )?;
        self.lock()
            .register(native, thread.clone(), fork.get("permission"));
        Ok(thread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: &str, ordinal: i64, native: Option<&str>) -> ProviderTurn {
        let driver = crate::adapter::driver();
        let native = native.map(|id| json!({"driver": driver, "nativeId": id, "strength": "weak"}));
        record(
            &driver,
            json!({
                "id": id, "providerThreadId": "thread", "nodeId": "node", "runAttemptId": null,
                "nativeTurnRef": native, "ordinal": ordinal, "status": "completed",
                "startedAt": null, "completedAt": null,
            }),
        )
        .unwrap()
    }

    #[test]
    fn a_copy_ends_where_the_next_turn_began() {
        let turns = [
            turn("c", 3, Some("msg_3")),
            turn("a", 1, Some("msg_1")),
            turn("b", 2, None),
        ];
        let after = |id: &str| {
            let id = ProviderTurnId::try_from(id.to_owned()).unwrap();
            boundary_after(&turns, &id)
        };
        assert_eq!(after("a"), Some("msg_3"));
        // Nothing after the last: all of the session is kept.
        assert_eq!(after("c"), None);
        assert_eq!(after("gone"), None);
    }
}
