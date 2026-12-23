//! How a turn ends (`finalizeTurn`), and what Pi is asked for then: the place
//! of the turn in its session tree and how full the context is.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_contracts::OrchestrationV2TurnItemStatus as ItemStatus;
use talia_model::*;
use talia_provider::{AdapterEvent, Disposition, SteerStatus, TerminalStatus, TurnFailure};

use super::items::Phase;
use super::{Shared, State, TreeRefs, Turn, record};

pub(super) const PI_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SHORT: Duration = Duration::from_secs(2);

/// A count Pi reports: cut to a whole number, never below zero.
pub(super) fn count(value: &Value) -> Option<u64> {
    let number = value.as_f64().filter(|number| number.is_finite())?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(number.max(0.0) as u64)
}

/// Pi counts uncached input, cache reads and cache writes apart; the input of
/// the record holds all three.
pub(super) fn message_usage(usage: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    let cached = count(&usage["cacheRead"]);
    if let Some(input) = count(&usage["input"]) {
        let written = count(&usage["cacheWrite"]).unwrap_or(0);
        out.insert(
            "inputTokens".to_owned(),
            (input + cached.unwrap_or(0) + written).into(),
        );
    }
    if let Some(cached) = cached {
        out.insert("cachedInputTokens".to_owned(), cached.into());
    }
    if let Some(output) = count(&usage["output"]) {
        out.insert("outputTokens".to_owned(), output.into());
    }
    out
}

fn turn_usage(turn: &Turn, completed: bool) -> Value {
    let usage = &turn.usage;
    if usage.counted == 0 {
        return json!({
            "usageScope": "main_agent",
            "usageStatus": "unavailable",
            "hasSubagents": turn.used_subagents,
        });
    }
    let complete = completed && usage.counted == usage.messages;
    json!({
        "usageScope": "main_agent",
        "usageStatus": if complete { "complete" } else { "partial" },
        "inputTokens": usage.input + usage.cache_read + usage.cache_write,
        "cachedInputTokens": usage.cache_read,
        "cacheCreationTokens": usage.cache_write,
        "outputTokens": usage.output,
        "hasSubagents": turn.used_subagents,
    })
}

struct Entry {
    parent: Option<String>,
    user: bool,
}

struct Listing {
    entries: HashMap<String, Entry>,
    leaf: Option<String>,
}

/// `piSessionListing`: `None` for anything it cannot trust.
fn listing(data: &Value) -> Option<Listing> {
    let leaf = match data.get("leafId")? {
        Value::Null => None,
        Value::String(leaf) => Some(leaf.clone()),
        _ => return None,
    };
    let mut entries = HashMap::new();
    for raw in data["entries"].as_array()? {
        let id = raw["id"].as_str()?.to_owned();
        let parent = match raw.get("parentId")? {
            Value::Null => None,
            Value::String(parent) => Some(parent.clone()),
            _ => return None,
        };
        let user = raw["type"] == "message" && raw["message"]["role"] == "user";
        if entries.insert(id, Entry { parent, user }).is_some() {
            return None;
        }
    }
    Some(Listing { entries, leaf })
}

struct Walk {
    count: usize,
    /// The user's messages on the way, the newest first.
    users: Vec<String>,
    reached_stop: bool,
}

/// From a leaf towards the root, until `stop`. `None`: the entries form a ring.
fn walk(tree: &Listing, leaf: Option<&str>, stop: Option<&str>) -> Option<Walk> {
    let mut visited = HashSet::new();
    let mut users = Vec::new();
    let mut current = leaf.map(str::to_owned);
    while let Some(id) = current.clone() {
        if Some(id.as_str()) == stop {
            break;
        }
        let Some(entry) = tree.entries.get(&id) else {
            break;
        };
        if !visited.insert(id.clone()) {
            return None;
        }
        if entry.user {
            users.push(id);
        }
        current.clone_from(&entry.parent);
    }
    Some(Walk {
        count: visited.len(),
        users,
        reached_stop: current.as_deref() == stop,
    })
}

impl Shared {
    async fn entries(&self, since: Option<&str>, limit: Duration) -> Option<Listing> {
        let mut command = json!({ "type": "get_entries" });
        if let Some(since) = since {
            command["since"] = since.into();
        }
        let data = self.request_within(command, limit).await.ok()?;
        listing(&data)
    }

    /// `captureTurnTreeRefs`.
    pub(super) async fn tree_refs(&self, state: &mut State, limit: Duration) -> Option<TreeRefs> {
        let was_stale = state.leaf_stale;
        let previous = state.leaf.clone();
        let full = was_stale || previous.is_none();
        let since = if full { None } else { previous.as_deref() };
        let newer = self.entries(since, limit).await;
        let turn = newer
            .as_ref()
            .and_then(|it| walk(it, it.leaf.as_deref(), previous.as_deref()));
        let rewound = previous.is_some() && turn.as_ref().is_some_and(|it| !it.reached_stop);
        // `since` ends at the previous leaf; a rewound branch needs the whole tree.
        let whole = if rewound && !full {
            self.entries(None, limit).await
        } else {
            None
        };
        let (Some(newer), Some(turn)) = (newer, turn) else {
            state.leaf_stale = true;
            return None;
        };
        let tree = if rewound && !full {
            let Some(whole) = &whole else {
                state.leaf_stale = true;
                return None;
            };
            whole
        } else {
            &newer
        };
        state.leaf.clone_from(&newer.leaf);
        state.leaf_stale = false;
        // Only a whole walk to the root proves what survived, and the old leaf
        // must be in the tree to show a rewind and not another session.
        let branch = match &previous {
            Some(previous) if rewound && tree.entries.contains_key(previous) => {
                walk(tree, newer.leaf.as_deref(), None)
            }
            _ => None,
        };
        let native_turn = if was_stale {
            // A stale cursor spans earlier turns.
            None
        } else if let Some(first) = turn.users.last() {
            Some(Some(first.clone()))
        } else {
            (turn.count == 0).then_some(None)
        };
        Some(TreeRefs {
            native_turn,
            leaf: newer.leaf,
            retained: branch.filter(|it| it.reached_stop).map(|it| it.users),
        })
    }

    /// `readTokenUsage`: how full the context is.
    async fn context_usage(&self, turn: &Turn, now: Timestamp) -> Option<Value> {
        let command = json!({ "type": "get_session_stats" });
        let stats = self.request_within(command, SHORT).await.ok()?;
        let context = &stats["contextUsage"];
        let max = count(&context["contextWindow"]).filter(|max| *max > 0)?;
        let used = count(&context["tokens"]).or(turn.compaction_after)?;
        // The stats' `tokens` are whole-session totals; the breakdown is the
        // turn's last message's.
        let mut out = turn.message_usage.clone().unwrap_or_default();
        out.insert("usedTokens".to_owned(), used.into());
        out.insert("maxTokens".to_owned(), max.into());
        out.insert("updatedAt".to_owned(), json!(now));
        Some(Value::Object(out))
    }

    /// `finalizeTurn`: ends the running turn, once. `read_usage` is off when Pi
    /// is gone.
    pub(super) async fn finalize(self: &Arc<Self>, state: &mut State, read_usage: bool) {
        let Some(mut turn) = state.take_turn() else {
            return;
        };
        let interrupted = turn.interrupted || turn.native_aborted;
        let now = state.now();
        state.complete_streams(&mut turn);
        let streamed: Vec<(String, String)> = turn.streamed_tools.drain(..).collect();
        for (call, name) in streamed {
            let event = json!({ "toolCallId": call, "toolName": name, "isError": true });
            state.tool_item(&mut turn, &event, Phase::End);
        }
        turn.stream_blocks.clear();
        if let Some(compaction) = turn.compaction.take() {
            let status = if interrupted {
                "cancelled"
            } else if turn.failure.is_none() {
                "completed"
            } else {
                "failed"
            };
            state.compaction_row(&mut turn, &compaction, status, Map::new());
        }
        if (interrupted || turn.failure.is_none())
            && let Some(retrying) = turn.retrying.take()
        {
            let status = if interrupted {
                ItemStatus::Interrupted
            } else {
                ItemStatus::Completed
            };
            state.retry_row(&turn, &retrying, status);
        }
        self.cancel_prompts(state).await;
        // Stop or the end of Pi drops its queue, so an unread steer is lost.
        let unread: Vec<MessageId> = turn.unread_steers.drain(..).collect();
        for message in unread {
            let status = if interrupted || state.closed {
                SteerStatus::Cancelled
            } else {
                SteerStatus::Completed
            };
            state.steer(&turn, message, status, false);
        }
        let refs = match turn.stop_refs.take() {
            Some(refs) => refs,
            None => self.tree_refs(state, PI_REQUEST_TIMEOUT).await,
        };
        let usage = if read_usage {
            self.context_usage(&turn, now).await
        } else {
            None
        };
        let failure = turn.rejected.clone().or_else(|| turn.failure.clone());
        let failure = failure.filter(|_| !interrupted);
        let status = if interrupted {
            "interrupted"
        } else if failure.is_some() {
            "failed"
        } else {
            "completed"
        };

        let mut fields = turn.record.clone();
        let mut set = |key: &str, value: Value| {
            fields.insert(key.to_owned(), value);
        };
        match refs.as_ref().and_then(|it| it.native_turn.as_ref()) {
            Some(Some(entry)) => set("nativeTurnRef", state.native_ref(entry, "strong")),
            Some(None) => set("nativeTurnRef", Value::Null),
            None => {}
        }
        if let Some(reference) = state
            .thread
            .as_ref()
            .and_then(|it| it.record.native_thread_ref.as_ref())
        {
            set("nativeThreadRef", json!(reference));
        }
        set("status", status.into());
        set("completedAt", json!(now));
        if let Some(usage) = usage {
            set("tokenUsage", usage);
        }
        set("turnTokenUsage", turn_usage(&turn, status == "completed"));
        if let Some(model) = &turn.reported_model {
            set("model", model.as_str().into());
        }
        match record::<ProviderTurn>(&state.driver, Value::Object(fields)) {
            Ok(record) => state.emit(AdapterEvent::TurnUpdated {
                thread: Some(turn.thread.clone()),
                turn: Box::new(record),
                retained_requests: None,
            }),
            Err(error) => tracing::error!(%error, "dropped a provider turn of Pi"),
        }

        let mut patch = json!({ "status": "idle" });
        if let Some(refs) = &refs {
            patch["nativeConversationHeadRef"] = refs
                .leaf
                .as_ref()
                .map_or(Value::Null, |leaf| state.native_ref(leaf, "strong"));
        }
        state.thread_changed(patch, refs.and_then(|it| it.retained));
        let message = failure.as_ref().map(|it| it.message.to_string());
        let session = if failure.is_some() { "error" } else { "ready" };
        state.session_status(session, message.as_deref());

        if failure.is_none() && !interrupted {
            self.suggest(state, &turn);
        }
        let terminal = match failure {
            Some(failure) => {
                let native = format!("terminal-failure:{}", turn.id);
                let retrying = turn.retrying.clone();
                match &retrying {
                    Some(retrying) => {
                        let mut retrying = retrying.clone();
                        retrying.failure = failure.clone();
                        state.retry_row(&turn, &retrying, ItemStatus::Failed);
                    }
                    None => state.error_row(&mut turn, &native, None, &failure),
                }
                TerminalStatus::Failed(Box::new(TurnFailure {
                    failure,
                    #[allow(clippy::cast_possible_wrap)]
                    item_ordinal: turn.ordinal(&native) as i64,
                    item_id: None,
                    rate_limited: None,
                    model_cooldown: None,
                    retry: retrying.as_ref().map(|it| it.retry.clone()),
                    retry_started_at: retrying.as_ref().map(|it| it.started),
                    child_turns_continue: !state.closed
                        && (state.subagents.runs_in(&turn.id)
                            || state.open_tools.values().any(|owner| *owner == turn.id)),
                }))
            }
            None if interrupted => TerminalStatus::Interrupted { reason: None },
            None => TerminalStatus::Completed { reason: None },
        };
        state.emit(AdapterEvent::TurnTerminal {
            provider_thread: turn.provider_thread.clone(),
            turn: turn.id.clone(),
            run_ordinal: turn.run_ordinal,
            status: terminal,
            disposition: Disposition::Reusable,
            prompt_dropped: false,
            retained_requests: None,
        });
        if let Some(thread) = state.thread.as_mut() {
            thread.settled = Some(turn.id.clone());
            turn.over = true;
            state.past.push(turn);
            state.prune_past();
        }
    }
}
