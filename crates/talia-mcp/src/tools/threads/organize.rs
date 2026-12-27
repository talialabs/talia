//! `t3_thread_organize` (`mcp/toolkits/thread/handlers.ts`), with the settle
//! that waits for the caller's turn (`settleAfterRun`).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_kernel::RecordFilter;
use talia_model::{RecordField, RunId, ThreadId};
use talia_prims::clock;
use talia_store::rusqlite::{OptionalExtension as _, params};

use super::{Services, output};
use crate::caller::Caller;
use crate::tool::{ToolError, ToolOutput};
use crate::tools::access::{failed, id_argument, unavailable};

/// `INDEFINITE_SNOOZE_UNTIL`
const INDEFINITE_SNOOZE_UNTIL: &str = "9999-12-31T23:59:59.000Z";
/// How long a settle waits for the turn that asked for it.
const SETTLE_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
const POLL: Duration = Duration::from_secs(1);
const DIGITS: &[u8; 26] = b"abcdefghijklmnopqrstuvwxyz";

fn ended(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "interrupted" | "cancelled" | "rolled_back"
    )
}

/// The midpoint of nothing and `high`, as fractions written in the digits.
fn midpoint(high: &[u8]) -> Option<String> {
    let shared = high.iter().take_while(|digit| **digit == DIGITS[0]).count();
    if shared > 0 {
        let rest = midpoint(&high[shared..])?;
        let prefix = String::from_utf8_lossy(&high[..shared]);
        return Some(format!("{prefix}{rest}"));
    }
    let top = match high.first() {
        None => DIGITS.len(),
        Some(first) => DIGITS.iter().position(|digit| digit == first)?,
    };
    if top > 1 {
        return Some(char::from(DIGITS[top.div_ceil(2)]).to_string());
    }
    if high.len() > 1 {
        return Some(char::from(high[0]).to_string());
    }
    Some(format!("{}{}", char::from(DIGITS[0]), midpoint(&[])?))
}

/// A key that sorts above every key there is (`topOfPinnedRunOrderKey`);
/// `None` when the first of them is not a key.
fn top_of_pinned(keys: &[String]) -> Option<String> {
    let first = keys.iter().min().map_or("", String::as_str);
    let (tier, plain) = match first.strip_prefix('0') {
        Some(plain) => ("0", plain),
        None => ("", first),
    };
    let valid = first.is_empty()
        || (!plain.is_empty()
            && plain.bytes().all(|byte| DIGITS.contains(&byte))
            && !plain.ends_with('a'));
    if !valid {
        return None;
    }
    Some(format!("{tier}{}", midpoint(plain.as_bytes())?))
}

/// What was so when the agent asked to have its thread settled.
struct Asked {
    thread_id: ThreadId,
    run_id: RunId,
    at: String,
    sequence: i64,
}

impl Services {
    async fn log_sequence(&self) -> Result<i64, ToolError> {
        let read = self.store.get().read(|conn| {
            let sql = "SELECT IFNULL(MAX(sequence), 0) FROM orchestration_events";
            Ok::<i64, talia_store::Error>(conn.query_row(sql, [], |row| row.get(0))?)
        });
        read.await.map_err(failed)
    }

    /// Whether the thread was unsettled by hand since.
    async fn kept_active(&self, asked: &Asked) -> Result<bool, ToolError> {
        let thread = asked.thread_id.as_str().to_owned();
        let after = asked.sequence;
        let read = self.store.get().read(move |conn| {
            let sql = "SELECT 1 FROM orchestration_events WHERE stream_id = ?1 \
                 AND sequence > ?2 AND event_type = 'thread.unsettled' \
                 AND json_extract(payload_json, '$.settledOverride') = 'active' LIMIT 1";
            let found = conn.query_row(sql, params![thread, after], |_| Ok(()));
            Ok::<bool, talia_store::Error>(found.optional()?.is_some())
        });
        read.await.map_err(failed)
    }

    /// One look at the run the settle waits for. True when nothing is left to
    /// wait for.
    async fn try_settle(&self, asked: &Asked) -> Result<bool, ToolError> {
        // This looks every second for as long as the turn takes, so only the run
        // is read until it ends.
        let only = RecordFilter {
            run_ids: Some(vec![asked.run_id.clone()]),
            ..RecordFilter::default()
        };
        let found = self
            .reads()?
            .thread_records(&asked.thread_id, &[RecordField::Runs], only)
            .await
            .map_err(unavailable)?;
        let Some(run) = found.runs.first() else {
            return Ok(true);
        };
        let run = serde_json::to_value(run).map_err(unavailable)?;
        if !ended(run["status"].as_str().unwrap_or_default()) {
            return Ok(false);
        }
        let fields = [
            RecordField::Runs,
            RecordField::Messages,
            RecordField::TurnItems,
        ];
        let filter = RecordFilter {
            turn_item_types: Some(vec!["user_message"]),
            turn_item_run_id: Some(asked.run_id.clone()),
            ..RecordFilter::default()
        };
        let records = self
            .reads()?
            .thread_records(&asked.thread_id, &fields, filter)
            .await
            .map_err(unavailable)?;
        let thread = serde_json::to_value(&records.thread).map_err(unavailable)?;
        let runs = serde_json::to_value(&records.runs).map_err(unavailable)?;
        let runs = runs.as_array().map(Vec::as_slice).unwrap_or_default();
        let id = json!(asked.run_id);
        let Some(run) = runs.iter().find(|run| run["id"] == id) else {
            return Ok(true);
        };
        let status = run["status"].as_str().unwrap_or_default();
        if !ended(status) {
            return Ok(false);
        }
        if status != "completed" {
            return Ok(true);
        }
        // A message steered into the run and read after the request supersedes it.
        let items = serde_json::to_value(&records.turn_items).map_err(unavailable)?;
        let steered = items.as_array().into_iter().flatten().any(|item| {
            item["type"] == "user_message"
                && item["runId"] == id
                && matches!(
                    item["inputIntent"].as_str(),
                    Some("steer" | "promoted_queued_to_steer")
                )
                && item["completedAt"]
                    .as_str()
                    .is_some_and(|at| at >= asked.at.as_str())
        });
        // Settling ends every watch: one started since must outlive it.
        let watched = { thread["pullRequests"].as_array().into_iter().flatten() }
            .filter_map(|link| link["watch"]["startedAt"].as_str())
            .any(|at| at >= asked.at.as_str());
        if steered || watched || self.kept_active(asked).await? {
            return Ok(true);
        }
        let messages = serde_json::to_value(&records.messages).map_err(unavailable)?;
        let messages = messages.as_array().map(Vec::as_slice).unwrap_or_default();
        let automatic = |id: &Value| {
            messages.iter().any(|message| {
                message["id"] == *id
                    && (!message["notification"].is_null()
                        || !message["delegatedCompletion"].is_null())
            })
        };
        let ordinal = run["ordinal"].as_u64();
        let following: Vec<&Value> = runs
            .iter()
            .filter(|later| later["ordinal"].as_u64() > ordinal)
            // Send now cancels a queued run and moves its message into the turn.
            .filter(|later| {
                later["status"] != "cancelled"
                    || !messages.iter().any(|message| {
                        message["id"] == later["userMessageId"] && message["runId"] == id
                    })
            })
            .collect();
        // A wake alone does not keep the thread; a message steered into it does.
        let written = messages.iter().any(|message| {
            message["role"] == "user"
                && following
                    .iter()
                    .any(|later| later["id"] == message["runId"])
                && !automatic(&message["id"])
        });
        if written
            || following
                .iter()
                .any(|later| !automatic(&later["userMessageId"]))
        {
            return Ok(true);
        }
        let status = |later: &&Value| later["status"].as_str().unwrap_or_default().to_owned();
        if following
            .iter()
            .any(|later| status(later) != "queued" && !ended(&status(later)))
        {
            return Ok(false);
        }
        // A wake cancelled before it started did nothing.
        if following.iter().any(|later| {
            let unstarted = status(later) == "cancelled" && later["startedAt"].is_null();
            !matches!(status(later).as_str(), "queued" | "completed") && !unstarted
        }) {
            return Ok(true);
        }
        let command = json!({
            "type": "thread.settle",
            "commandId": format!("server:settle-after-run:{}:{}", asked.run_id, asked.sequence),
            "threadId": asked.thread_id,
        });
        let command: talia_model::ClientCommand =
            serde_json::from_value(command).map_err(unavailable)?;
        let dispatcher = self
            .dispatcher
            .get()
            .ok_or_else(|| unavailable("no dispatcher"))?;
        let settled = dispatcher
            .dispatch(command.into(), Default::default())
            .await;
        if let Err(error) = settled {
            tracing::warn!(%error, "the thread stays active");
        }
        Ok(true)
    }

    /// Waits for the run to end and settles the thread, unless something said
    /// since keeps it active.
    async fn settle_after_run(self: Arc<Self>, asked: Asked) {
        let waiting = Arc::clone(&self.env.get().clock);
        let looks = async {
            loop {
                match self.try_settle(&asked).await {
                    Ok(true) => return,
                    Ok(false) => {}
                    Err(error) => {
                        tracing::warn!(%error, "the thread stays active");
                        return;
                    }
                }
                waiting.sleep(POLL).await;
            }
        };
        if clock::timeout(waiting.as_ref(), SETTLE_WAIT, looks)
            .await
            .is_none()
        {
            tracing::warn!("a turn outlived the wait to settle its thread");
        }
    }

    pub(super) async fn organize_thread(
        self: &Arc<Self>,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let named = id_argument(arguments, "threadId");
        let calling = self.writing_caller(caller, named).await?;
        let (_, thread) = self.thread(caller, named).await?;
        let thread_id = thread.id.clone();
        let action = arguments.get("action").and_then(Value::as_str);
        let action = action.unwrap_or_default();
        let own = Some(&thread_id) == caller.thread_id();
        if action == "settle" && own {
            let shell = self.shell(thread_id.as_str()).await.map_err(unavailable)?;
            let active = shell.and_then(|shell| shell["activeRunId"].as_str().map(str::to_owned));
            if let Some(run) = active {
                let at = serde_json::to_value(self.env.get().now()).map_err(unavailable)?;
                let asked = Asked {
                    thread_id,
                    run_id: RunId::new(run).map_err(unavailable)?,
                    at: at.as_str().unwrap_or_default().to_owned(),
                    sequence: self.log_sequence().await?,
                };
                tokio::spawn(Arc::clone(self).settle_after_run(asked));
                let answer = json!({ "settlesWhenTurnEnds": true });
                return Ok(output("t3_thread_organize", &answer));
            }
        }
        let kind = match action {
            "mark_unread" => "thread.mark-unread".to_owned(),
            action => format!("thread.{action}"),
        };
        let mut command = json!({
            "type": kind,
            "commandId": self.new_command_id(),
            "threadId": thread_id,
        });
        match action {
            "snooze" => {
                let until = arguments.get("snoozedUntil").cloned();
                command["snoozedUntil"] = until.unwrap_or_else(|| json!(INDEFINITE_SNOOZE_UNTIL));
            }
            "unsnooze" | "unsettle" => command["reason"] = json!("user"),
            // A key is always sent, as the web app does.
            "pin" => {
                let read = self.store.get().read(|conn| {
                    let mut statement = conn.prepare_cached(
                        "SELECT json_extract(payload_json, '$.pinOrderKey') \
                         FROM orchestration_v2_projection_threads \
                         WHERE deleted_at IS NULL AND archived_at IS NULL \
                           AND json_extract(payload_json, '$.pinnedAt') IS NOT NULL",
                    )?;
                    let keys = statement.query_map([], |row| row.get::<_, Option<String>>(0))?;
                    Ok::<_, talia_store::Error>(keys.collect::<Result<Vec<_>, _>>()?)
                });
                let keys: Vec<String> = read.await.map_err(failed)?.into_iter().flatten().collect();
                if let Some(key) = top_of_pinned(&keys) {
                    command["orderKey"] = json!(key);
                }
            }
            _ => {}
        }
        let dispatched = self.dispatch(&calling, command).await;
        let dispatched = dispatched.map_err(ToolError::from)?;
        Ok(output(
            "t3_thread_organize",
            &json!({ "sequence": dispatched.sequence }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What upstream's `topOfPinnedRunOrderKey` answered under Node.
    #[test]
    fn a_new_pin_sorts_above_the_others_as_upstream_places_it() {
        for (keys, key) in [
            (&[][..], Some("n")),
            (&["n"], Some("h")),
            (&["b"], Some("an")),
            (&["ab"], Some("aan")),
            (&["a"], None),
            (&["m", "c"], Some("b")),
            (&["0n"], Some("0h")),
            (&["0b"], Some("0an")),
            (&["bn"], Some("b")),
            (&["aab"], Some("aaan")),
            (&["z"], Some("n")),
            (&["A"], None),
            (&["d"], Some("c")),
        ] {
            let keys: Vec<String> = keys.iter().map(|key| (*key).to_owned()).collect();
            assert_eq!(top_of_pinned(&keys).as_deref(), key, "{keys:?}");
        }
    }
}
