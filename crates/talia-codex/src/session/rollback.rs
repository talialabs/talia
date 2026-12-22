//! Undo: Codex forgets the newest turns of a thread (`rollbackThread` and
//! `CodexThreadRevert.ts`).
//!
//! `thread/revert` rewrites the history Codex keeps, and nothing here can bring
//! a turn back. So it is only ever told the oldest turn to forget after Codex
//! itself listed the turns: [`oldest_after`] stops at the turn that stays and
//! refuses when it is not there, [`oldest_known`] takes only turns this server
//! recorded.

use std::collections::HashSet;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_model::*;
use talia_provider::{RollbackTarget, RollbackThread, ThreadSnapshot};

use super::{Failed, Shared, built, required_native_id};
use crate::adapter::DRIVER;
use crate::events::time_of;

/// What `thread/read` says without the turns.
pub(super) struct Metadata {
    /// Only paginated history can be reverted.
    pub paginated: bool,
    loaded: bool,
    cwd: Option<String>,
}

/// `isTerminalProviderTurn`: Codex has the turn, and it ended.
fn has_ended(turn: &ProviderTurn) -> bool {
    use talia_contracts::OrchestrationV2ProviderTurnStatus as Status;
    turn.native_turn_ref.is_some()
        && matches!(
            turn.status,
            Status::Completed | Status::Interrupted | Status::Failed | Status::Cancelled
        )
}

/// `terminalTurnsAfterBoundary`. `None` when the turn is not among them.
pub(super) fn ended_after<'a>(
    turns: impl Iterator<Item = &'a ProviderTurn> + Clone,
    boundary: &ProviderTurnId,
) -> Option<Vec<&'a ProviderTurn>> {
    let last = turns.clone().find(|turn| turn.id == *boundary)?.ordinal;
    let after = turns.filter(|turn| turn.ordinal > last && has_ended(turn));
    Some(after.collect())
}

pub(super) fn native_turn(turn: &ProviderTurn) -> Option<&str> {
    let native = turn.native_turn_ref.as_ref()?;
    native.native_id.as_ref().map(|id| id.as_str())
}

/// `resolveCodexRollbackTurns`: the turns to forget.
fn forgotten(input: &RollbackThread) -> Result<Vec<&ProviderTurn>, Failed> {
    let thread = &input.provider_thread.id;
    let RollbackTarget::Turn { turn, .. } = &input.target else {
        return Ok(input.turns.iter().filter(|turn| has_ended(turn)).collect());
    };
    let refused = |why: String| {
        Failed::Refused(format!(
            "Cannot roll back Codex thread {thread} to provider turn {}: {why}.",
            turn.id
        ))
    };
    if turn.provider_thread_id != *thread {
        let owner = &turn.provider_thread_id;
        return Err(refused(format!(
            "target turn belongs to provider thread {owner}"
        )));
    }
    ended_after(input.turns.iter(), &turn.id).ok_or_else(|| {
        refused("target turn was not found in durable provider turn history".to_owned())
    })
}

impl Shared {
    /// `rollbackThread`.
    pub(super) async fn roll_back(
        self: &Arc<Self>,
        input: &RollbackThread,
    ) -> Result<ThreadSnapshot, Failed> {
        let thread = &input.provider_thread;
        let native = required_native_id(thread)?;
        let forgotten = forgotten(input)?;
        let head = match &input.target {
            RollbackTarget::Turn { turn, .. } => turn.native_turn_ref.as_ref(),
            RollbackTarget::ThreadStart { .. } => None,
        };
        let mut after = thread.clone();
        after.native_conversation_head_ref = built(json!(head))?;
        after.status = built(json!("idle"))?;
        let mut snapshot = ThreadSnapshot {
            provider_thread: after,
            messages: Vec::new(),
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        };
        if forgotten.is_empty() {
            return Ok(snapshot);
        }
        let kept = match &input.target {
            RollbackTarget::Turn { turn, .. } => native_turn(turn),
            RollbackTarget::ThreadStart { .. } => None,
        };
        let known: Vec<&str> = { forgotten.iter() }
            .filter_map(|turn| native_turn(turn))
            .collect();
        if kept.is_none() && known.is_empty() {
            return Err(Failed::Refused(format!(
                "Cannot roll back Codex thread {native}: no recorded native turn IDs are available for the turns being removed."
            )));
        }
        self.stop_children(&thread.id).await?;
        let metadata = self.metadata(native).await?;
        if !metadata.paginated {
            return Err(Failed::Refused(format!(
                "Cannot roll back Codex thread {native}: the thread uses legacy history, which Codex 0.156 cannot revert."
            )));
        }
        // The other server goes on with this one, turns and all. The turns of a
        // copy keep their ids.
        let copy;
        let native = if self.adapter.host.is_shared(native) {
            copy = self.copy(thread, metadata.cwd.as_deref()).await?;
            copy.as_str()
        } else {
            // Codex reverts only what is loaded. A restart and an idle release
            // unload it.
            if !metadata.loaded {
                let params = self.saved_params(thread, metadata.cwd.as_deref()).await?;
                let answer = self.load("thread/resume", native, &params).await?;
                self.update(|state, now| state.events.resumed_with(native, &answer, now));
            }
            native
        };
        let oldest = match kept {
            Some(kept) => self.oldest_after(native, kept, forgotten.len()).await?,
            None => self.oldest_known(native, known).await?,
        };
        let answer = match oldest {
            None => {
                let params = json!({ "threadId": native, "includeTurns": false });
                self.client.request("thread/read", Some(params)).await?
            }
            Some(turn) => {
                let params = json!({ "threadId": native, "beforeTurnId": turn });
                self.client.request("thread/revert", Some(params)).await?
            }
        };
        self.lock().events.reverted(native);
        self.fill(&mut snapshot, &answer)?;
        Ok(snapshot)
    }

    /// `readThreadSnapshot`.
    pub(super) async fn read(&self, thread: &ProviderThread) -> Result<ThreadSnapshot, Failed> {
        let native = required_native_id(thread)?;
        let params = json!({ "threadId": native, "includeTurns": true });
        let answer = self.client.request("thread/read", Some(params)).await?;
        let mut snapshot = ThreadSnapshot {
            provider_thread: thread.clone(),
            messages: Vec::new(),
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        };
        self.fill(&mut snapshot, &answer)?;
        Ok(snapshot)
    }

    /// What Codex says the thread is now.
    fn fill(&self, snapshot: &mut ThreadSnapshot, answer: &Value) -> Result<(), Failed> {
        let native = &answer["thread"];
        let thread = &mut snapshot.provider_thread;
        thread.native_thread_ref = built(json!({
            "driver": DRIVER,
            "nativeId": native["id"],
            "strength": "strong",
        }))?;
        thread.updated_at = time_of(&native["updatedAt"], self.adapter.host.env.now());
        snapshot.provider_payload = Some(native.clone());
        Ok(())
    }

    /// `readCodexThreadHistoryMetadata`.
    pub(super) async fn metadata(&self, native: &str) -> Result<Metadata, Failed> {
        let params = json!({ "threadId": native, "includeTurns": false });
        let answer = self.client.request("thread/read", Some(params)).await?;
        let thread = &answer["thread"];
        Ok(Metadata {
            paginated: thread["historyMode"] == "paginated",
            loaded: thread["status"]["type"] != "notLoaded",
            cwd: thread["cwd"].as_str().map(str::to_owned),
        })
    }

    /// Turns from the newest on, page by page, until `each` has seen enough.
    /// `limit` gives the size of a page after so many turns.
    async fn turns(
        &self,
        native: &str,
        limit: impl Fn(usize) -> usize,
        mut each: impl FnMut(&str) -> bool,
    ) -> Result<(), Failed> {
        let mut cursor = Value::Null;
        let mut visited = HashSet::new();
        let mut seen = 0;
        loop {
            if !visited.insert(cursor.clone()) {
                return Err(Failed::Refused(
                    "Thread history pagination repeated a cursor.".to_owned(),
                ));
            }
            let params = json!({
                "threadId": native,
                "cursor": cursor,
                "limit": limit(seen).min(100),
                "sortDirection": "desc",
                "itemsView": "summary",
            });
            let page = { self.client.request("thread/turns/list", Some(params)) }.await?;
            let turns = page["data"].as_array().into_iter().flatten();
            for turn in turns.filter_map(|turn| turn["id"].as_str()) {
                seen += 1;
                if each(turn) {
                    return Ok(());
                }
            }
            cursor = page["nextCursor"].clone();
            if cursor.is_null() {
                return Ok(());
            }
        }
    }

    /// `revertCodexThreadAfterTurn`: the oldest turn newer than `kept`. Unlike a
    /// count it is safe to ask again: once `kept` is the newest there is none.
    async fn oldest_after(
        &self,
        native: &str,
        kept: &str,
        expected: usize,
    ) -> Result<Option<String>, Failed> {
        let (mut oldest, mut found) = (None, false);
        let look = |turn: &str| {
            found = turn == kept;
            if !found {
                oldest = Some(turn.to_owned());
            }
            found
        };
        self.turns(native, |_| expected + 1, look).await?;
        if !found {
            return Err(Failed::Refused(format!(
                "Turn {kept} is not in Codex thread {native}."
            )));
        }
        Ok(oldest)
    }

    /// `revertCodexThreadFromKnownTurns`: the oldest of these that Codex still
    /// has.
    async fn oldest_known(&self, native: &str, known: Vec<&str>) -> Result<Option<String>, Failed> {
        let mut left: HashSet<&str> = known.into_iter().collect();
        let mut oldest = None;
        let look = |turn: &str| {
            if left.remove(turn) {
                oldest = Some(turn.to_owned());
            }
            left.is_empty()
        };
        self.turns(native, |_| 100, look).await?;
        Ok(oldest)
    }

    /// `revertCodexThread`: forgets the newest `count` turns, whichever they
    /// are. Only for a copy that was just made.
    pub(super) async fn drop_newest(&self, native: &str, count: usize) -> Result<Value, Failed> {
        let (mut oldest, mut left) = (None, count);
        let look = |turn: &str| {
            oldest = Some(turn.to_owned());
            left -= 1;
            left == 0
        };
        self.turns(native, |seen| count - seen, look).await?;
        let (method, params) = match oldest {
            None => (
                "thread/read",
                json!({ "threadId": native, "includeTurns": false }),
            ),
            Some(turn) => (
                "thread/revert",
                json!({ "threadId": native, "beforeTurnId": turn }),
            ),
        };
        Ok(self.client.request(method, Some(params)).await?)
    }
}
