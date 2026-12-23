//! `t3_thread_list` (`OrchestratorMcpService.listThreads`).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use talia_contracts::DateTimeUtc;
use talia_model::ThreadId;
use talia_prims::{collate, js};
use talia_store::rusqlite::{self, Connection, params};
use unicode_normalization::UnicodeNormalization as _;

use super::access::{Services, failed, id_argument, text};
use super::item::json_bytes;
use super::rows::{self, Fields, View};
use super::{MAX_RESULT_BYTES, output};
use crate::caller::Caller;
use crate::tool::{ToolError, ToolOutput};

const DEFAULT_LIMIT: usize = 10;

/// What the filters look at before a row is built (`ActiveThreadListEntry`).
struct Candidate {
    id: String,
    title: String,
    updated_at: i64,
    lineage: Value,
    delegated: bool,
    settled: bool,
    snoozed_until: Option<i64>,
}

fn millis(text: &str) -> i64 {
    DateTimeUtc::parse(text).map_or(0, |time| time.epoch_millis())
}

/// `listActiveThreads`.
fn candidates(
    conn: &Connection,
    project: Option<&str>,
    thread: Option<&str>,
    archived: bool,
) -> Result<Vec<Candidate>, rusqlite::Error> {
    let mut statement = conn.prepare_cached(
        "SELECT thread_id, title, json_extract(payload_json, '$.updatedAt'),
           json_extract(payload_json, '$.lineage'),
           json_extract(payload_json, '$.delegatedFrom.environmentId') IS NOT NULL
             AND json_extract(payload_json, '$.delegatedFrom.threadId') IS NOT NULL,
           json_extract(payload_json, '$.settledOverride'),
           json_extract(payload_json, '$.snoozedUntil')
         FROM orchestration_v2_projection_threads
         WHERE deleted_at IS NULL AND (archived_at IS NOT NULL) = ?1
           AND (?2 IS NULL OR project_id = ?2)
           AND (?3 IS NULL OR thread_id = ?3)",
    )?;
    let rows = statement.query_map(params![archived, project, thread], |row| {
        let lineage: Option<String> = row.get(3)?;
        let snoozed: Option<String> = row.get(6)?;
        Ok(Candidate {
            id: row.get(0)?,
            title: row.get(1)?,
            updated_at: millis(&row.get::<_, String>(2)?),
            lineage: lineage
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default(),
            delegated: row.get(4)?,
            settled: row.get::<_, Option<String>>(5)?.as_deref() == Some("settled"),
            snoozed_until: snoozed.as_deref().map(millis),
        })
    })?;
    rows.collect()
}

impl Candidate {
    /// `listProjectThreads`: side chats are never listed.
    fn is_listed(&self, subagents: bool) -> bool {
        let flag = |key: &str| self.lineage[key] == true;
        let subagent = self.lineage["relationshipToParent"] == "subagent";
        !flag("sideChat") && (subagents || !(subagent || flag("workflowStep") || self.delegated))
    }
}

/// The id a launch by this caller with this key gives its thread
/// (`launchCommandId`).
fn launched_id(caller: &Caller, key: &str) -> String {
    let namespace = caller.namespace();
    let pair = talia_json::stringify(&json!([namespace, key]));
    let digest = Sha256::digest(pair.as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("mcp:launch:{hex}")
}

struct Filters<'a> {
    arguments: &'a Map<String, Value>,
    now: i64,
}

impl Filters<'_> {
    fn flag(&self, key: &str) -> Option<bool> {
        self.arguments.get(key).and_then(Value::as_bool)
    }

    fn number(&self, key: &str) -> Option<usize> {
        let number = self.arguments.get(key)?.as_f64()?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the schema allows whole numbers from 0"
        )]
        Some(number as usize)
    }

    /// An empty list is no filter: some clients fill in every field.
    fn statuses(&self) -> Option<&Vec<Value>> {
        let statuses = self.arguments.get("statuses").and_then(Value::as_array);
        statuses.filter(|statuses| !statuses.is_empty())
    }

    fn admits(&self, thread: &Candidate, title: Option<&str>) -> bool {
        self.flag("settled")
            .is_none_or(|wanted| thread.settled == wanted)
            && title.is_none_or(|part| folded(&thread.title).contains(part))
            // Only a snooze that ends later can hold.
            && (self.flag("snoozed") != Some(true)
                || thread.snoozed_until.is_some_and(|until| until > self.now))
    }

    /// What only a built row tells.
    fn admits_row(&self, shell: &Value) -> bool {
        self.statuses()
            .is_none_or(|wanted| wanted.iter().any(|it| *it == rows::status(shell)))
            && self
                .flag("snoozed")
                .is_none_or(|wanted| rows::is_snoozed(shell, self.now) == wanted)
    }
}

fn folded(text: &str) -> String {
    js::to_lower_case(&text.nfc().collect::<String>())
}

/// How many rows fit into one answer, at least one
/// (`threadListRowsWithinBudget`).
fn within_budget(envelope: &Value, total: usize, rows: &[Value]) -> usize {
    let with_cursor = |cursor: Value| {
        let mut envelope = envelope.clone();
        envelope["nextCursor"] = cursor;
        json_bytes(&envelope)
    };
    let mut bytes = with_cursor(Value::Null).max(with_cursor(total.into()));
    for (count, row) in rows.iter().enumerate() {
        bytes += json_bytes(row) + usize::from(count > 0);
        if count > 0 && bytes > MAX_RESULT_BYTES {
            return count;
        }
    }
    rows.len()
}

impl Services {
    async fn built(&self, ids: Vec<String>) -> Result<Vec<Value>, ToolError> {
        let ids: Vec<ThreadId> = { ids.into_iter() }
            .filter_map(|id| ThreadId::try_from(id).ok())
            .collect();
        let shells = self
            .shells()
            .thread_shells(&ids)
            .await
            .map_err(list_failure)?;
        let mut shells: HashMap<String, Value> = { shells.into_iter() }
            .map(talia_shell::Shell::into_value)
            .filter_map(|shell| Some((text(&shell, "id")?.to_owned(), shell)))
            .collect();
        // In the order asked for, which the read does not keep.
        Ok(ids
            .iter()
            .filter_map(|id| shells.remove(id.as_str()))
            .collect())
    }

    pub(super) async fn list_threads(
        &self,
        caller: &Arc<Caller>,
        arguments: &Map<String, Value>,
    ) -> Result<ToolOutput, ToolError> {
        let _turn = self.history_read().await?;
        let calling = self.caller(caller).await?;
        let own_project = calling.own("projectId").map(str::to_owned);
        let filters = Filters {
            arguments,
            now: self.env.get().clock.now_millis(),
        };
        let project = if filters.flag("allProjects") == Some(true) {
            None
        } else if let Some(named) = id_argument(arguments, "projectId") {
            self.require_project(named).await?;
            Some(named.to_owned())
        } else {
            Some(own_project.ok_or_else(|| {
                ToolError::orchestrator(
                    "target_required",
                    "Pass projectId, or allProjects: true for every project. This MCP client is not running inside a T3 thread.",
                )
            })?)
        };
        let archived = filters.flag("archived") == Some(true);
        let launched = arguments.get("clientRequestId").and_then(Value::as_str);
        let launched = launched.map(|key| launched_id(caller, key));
        let wanted = project.clone();
        let found = self.store.get().read(move |conn| {
            candidates(conn, wanted.as_deref(), launched.as_deref(), archived)
                .map_err(talia_store::Error::from)
        });
        let mut found = found.await.map_err(list_failure)?;

        let subagents = filters.flag("includeSubagents") != Some(false);
        let title = arguments.get("titleContains").and_then(Value::as_str);
        let title = title.map(folded);
        found.retain(|it| it.is_listed(subagents) && filters.admits(it, title.as_deref()));
        found.sort_by(|left, right| {
            let by_time = right.updated_at.cmp(&left.updated_at);
            by_time.then_with(|| collate::locale_compare(&right.id, &left.id))
        });
        let ids: Vec<String> = found.into_iter().map(|thread| thread.id).collect();

        let cursor = filters.number("cursor").unwrap_or(0);
        let limit = filters.number("limit").unwrap_or(DEFAULT_LIMIT);
        let id_of = |shell: &Value| text(shell, "id").unwrap_or_default().to_owned();
        // The cursor counts `counted`, which a thread without a row is in too.
        let (page, counted, total) =
            if filters.statuses().is_none() && filters.flag("snoozed").is_none() {
                let counted: Vec<String> = ids.iter().skip(cursor).take(limit).cloned().collect();
                (self.built(counted.clone()).await?, counted, ids.len())
            } else {
                let mut shells = self.built(ids).await?;
                shells.retain(|shell| filters.admits_row(shell));
                let total = shells.len();
                let page: Vec<Value> = shells.into_iter().skip(cursor).take(limit).collect();
                let counted = page.iter().map(id_of).collect();
                (page, counted, total)
            };

        let view = View {
            caller,
            environment_id: self.environment_id().await?,
            now: filters.now,
        };
        let mut rows: Vec<Value> = page.iter().map(|shell| rows::row(&view, shell)).collect();
        let mut result = Fields::default();
        result
            .set("projectId", project)
            .set("currentThreadId", caller.thread_id().map(|id| id.as_str()))
            .set("threads", Vec::<Value>::new())
            .set("nextCursor", Value::Null)
            .set("total", total);
        let mut result = result.into_value();
        let kept = within_budget(&result, total, &rows);
        // A page cut short goes on at the first thread left out.
        let resume = match page.get(kept) {
            None => cursor + limit,
            Some(left_out) => {
                let left_out = id_of(left_out);
                cursor + counted.iter().position(|id| *id == left_out).unwrap_or(0)
            }
        };
        rows.truncate(kept);
        result["threads"] = rows.into();
        if resume < total {
            result["nextCursor"] = resume.into();
        }
        Ok(output("t3_thread_list", &result))
    }
}

fn list_failure(error: impl std::fmt::Display) -> ToolError {
    failed(format!("Unable to list threads: {error}"))
}
