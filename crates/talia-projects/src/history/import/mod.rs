//! `agentSessions.import` (`project/AgentSessionImporter.ts`): the recent
//! sessions of Claude, Codex and Pi in a project's folder, each as a settled
//! thread that a message takes up again in the agent's own session.
//!
//! The session files are another program's: they are only ever opened for
//! reading.

mod native;
mod parse;
mod read;
mod record;
mod select;
#[cfg(test)]
mod tests;
mod text;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{RpcError, RpcSink, Want};
use talia_contracts_rpc::AgentSessionSource as Source;
use talia_kernel::{
    DeletedContent, Dispatcher, EventSink, Reads, RecordFilter, SettingsReader, Write,
};
use talia_model::derive;
use talia_model::{Event, EventBody, EventDraft, ProviderThread, RecordField};
use talia_store::rusqlite::params;
use talia_store::{FromRow, Query as _};

pub(crate) use self::native::Native;
use self::parse::{Message, Role, Thread};
use self::read::Identity;
use self::select::{Outcome, Recorded, Sessions, Worktree};
use crate::paths::{expand_home, resolve};
use crate::rows;
use crate::service::Projects;

const PREFIX: &str = "agent-session-import:v2";
const RUNTIME_MODE: &str = "full-access";
/// What a deleted thread whose content is gone is called.
const TOMBSTONE: &str = "Deleted thread";

/// What the import needs of the rest of the server.
#[derive(Clone)]
pub(crate) struct Ports {
    pub projects: Arc<Projects>,
    pub settings: Want<dyn SettingsReader>,
    pub reads: Want<dyn Reads>,
    pub sink: Want<dyn EventSink>,
    pub dispatcher: Want<dyn Dispatcher>,
    pub purge: Want<dyn DeletedContent>,
}

fn die(error: impl std::fmt::Display) -> RpcError {
    RpcError::Die(error.to_string())
}

fn refused(tag: &str, project: &str) -> RpcError {
    RpcError::Fail(json!({ "_tag": tag, "projectId": project }))
}

fn unread(operation: &str, error: impl std::fmt::Display) -> RpcError {
    RpcError::Fail(json!({
        "_tag": "AgentSessionScanError",
        "operation": operation,
        "cause": { "name": "Error", "message": error.to_string() },
    }))
}

fn source_name(source: Source) -> &'static str {
    source.as_str()
}

fn default_model(source: Source) -> &'static str {
    match source {
        Source::ClaudeAgent => "claude-opus-5-5",
        Source::Codex => "gpt-6.3-astra",
        Source::Pi => "default",
    }
}

/// A Claude session is resumed by its id, which must be one Claude takes.
fn is_claude_session(id: &str) -> bool {
    let bytes = id.as_bytes();
    id.len() == 36
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => *byte == b'-',
            14 => (b'1'..=b'8').contains(byte),
            19 => matches!(byte.to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_hexdigit(),
        })
}

/// An event of the import: its id names what it is about, so that importing a
/// session again writes over it.
fn event(
    id: String,
    thread: &str,
    at: &str,
    kind: &str,
    payload: Value,
) -> Result<Event, RpcError> {
    // As upstream writes its own literal: a key it leaves out stays out.
    let body = talia_contracts::stored::as_written(|| EventBody::from_json(kind, payload))
        .ok_or_else(|| die(format!("unknown event type {kind}")))?
        .map_err(die)?;
    let at = serde_json::from_value(json!(at)).map_err(die)?;
    let thread = thread.try_into().map_err(die)?;
    Ok(EventDraft::new(thread, at, body).with_id(id.as_str().try_into().map_err(die)?))
}

/// The run-less turn item of the message at `index`, with its `own` fields, and
/// the id of the event that writes it.
fn history_item(thread: &str, index: usize, at: &str, own: Value) -> (String, Value) {
    let id = format!("{PREFIX}:turn-item:{thread}:{index:06}");
    let mut item = json!({
        "id": id,
        "threadId": thread,
        "runId": null,
        "nodeId": null,
        "providerThreadId": null,
        "providerTurnId": null,
        "nativeItemRef": null,
        "parentItemId": null,
        "ordinal": index + 1,
        "status": "completed",
        "title": null,
        "startedAt": at,
        "completedAt": at,
        "updatedAt": at,
    });
    if let (Some(item), Value::Object(own)) = (item.as_object_mut(), own) {
        item.extend(own);
    }
    (id, item)
}

/// The run-less events of one message (`importedMessageEvents`).
fn message_events(thread: &str, index: usize, message: &Message) -> Result<Vec<Event>, RpcError> {
    let suffix = format!("{index:06}");
    let message_id = format!("{thread}:{suffix}");
    let at = &message.created_at;
    let user = message.role == Role::User;
    let stored = json!({
        "createdBy": if user { "user" } else { "agent" },
        "creationSource": "server",
        "id": message_id,
        "threadId": thread,
        "runId": null,
        "nodeId": null,
        "role": if user { "user" } else { "assistant" },
        "text": message.text,
        "attachments": [],
        "streaming": false,
        "createdAt": at,
        "updatedAt": at,
    });
    let own = match user {
        true => json!({
            "createdBy": "user",
            "creationSource": "server",
            "type": "user_message",
            "messageId": message_id,
            "inputIntent": "turn_start",
            "text": message.text,
            "attachments": [],
        }),
        false => json!({
            "type": "assistant_message",
            "messageId": message_id,
            "text": message.text,
            "streaming": false,
        }),
    };
    let (item_id, item) = history_item(thread, index, at, own);
    Ok(vec![
        event(
            format!("{PREFIX}:message:{thread}:{suffix}"),
            thread,
            at,
            "message.updated",
            stored,
        )?,
        event(item_id, thread, at, "turn-item.updated", item)?,
    ])
}

/// The notice that only the latest messages came along.
fn truncated(thread: &str, at: &str, omitted: usize) -> Result<Event, RpcError> {
    let id = format!("{PREFIX}:history-truncated:{thread}");
    let were = if omitted == 1 {
        "message was"
    } else {
        "messages were"
    };
    let item = json!({
        "id": id,
        "threadId": thread,
        "runId": null,
        "nodeId": null,
        "providerThreadId": null,
        "providerTurnId": null,
        "nativeItemRef": null,
        "parentItemId": null,
        "ordinal": 0,
        "status": "completed",
        "title": null,
        "startedAt": at,
        "completedAt": at,
        "updatedAt": at,
        "type": "system_notice",
        "message": format!("{omitted} earlier {were} not imported. This thread keeps the first user message and the most recent history. The original session transcript is unchanged."),
    });
    event(id, thread, at, "turn-item.updated", item)
}

fn recorded_json(recorded: &Recorded) -> Value {
    let identity = &recorded.identity;
    json!({
        "filePath": identity.path,
        "size": identity.size,
        "mtimeMs": identity.modified,
        "device": identity.device,
        "inode": identity.inode,
        "birthtimeMs": identity.born,
        "provider": source_name(recorded.provider),
        "providerInstanceId": recorded.instance,
        "providerSessionId": recorded.session_id,
    })
}

/// `None` for an entry that cannot stand for a file.
fn recorded(value: &Value) -> Option<Recorded> {
    let inode = match &value["inode"] {
        Value::String(text) => text.clone(),
        // A number too large for JavaScript may have lost digits.
        Value::Number(number) => number.as_u64().filter(|id| *id < 1 << 53)?.to_string(),
        _ => return None,
    };
    let time = |name: &str| match &value[name] {
        Value::Null => Some(None),
        other => other.as_i64().map(Some),
    };
    Some(Recorded {
        provider: serde_json::from_value(value["provider"].clone()).ok()?,
        instance: value["providerInstanceId"].as_str()?.to_owned(),
        session_id: value["providerSessionId"].as_str()?.to_owned(),
        identity: Identity {
            path: value["filePath"].as_str()?.to_owned(),
            size: value["size"].as_u64()?,
            modified: time("mtimeMs")?,
            device: value["device"].as_u64()?,
            inode,
            born: time("birthtimeMs")?,
        },
    })
}

struct Runtime {
    thread: String,
    payload: String,
}

impl FromRow for Runtime {
    fn from_row(row: &talia_store::rusqlite::Row<'_>) -> talia_store::rusqlite::Result<Self> {
        Ok(Self {
            thread: row.get(0)?,
            payload: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        })
    }
}

struct Project {
    id: String,
    root: String,
}

struct Import {
    ports: Ports,
    project: Project,
    /// The threads of this run that hold their transcript.
    imported: HashSet<String>,
    count: u64,
    skipped: u64,
}

/// What came of one session: it was taken, there was nothing to take, or it
/// could not be.
enum Took {
    /// Made, or made anew: the only one counted as imported.
    Yes,
    /// An earlier import's thread holds the transcript now.
    Kept,
    Nothing,
    No,
}

/// The stored fields of a thread that the import looks at.
struct Stored(Value);

impl Stored {
    fn project(&self) -> &str {
        self.0["projectId"].as_str().unwrap_or_default()
    }

    fn deleted(&self) -> bool {
        !self.0["deletedAt"].is_null()
    }

    fn imported(&self) -> bool {
        self.0["historyOrigin"] == "v1_import"
    }
}

impl Import {
    async fn thread(&self, id: &str) -> Result<Option<Stored>, RpcError> {
        let reads = self.ports.reads.get().ok_or_else(|| die("no reads"))?;
        let id = id.try_into().map_err(die)?;
        let found = reads.find_thread(&id).await.map_err(die)?;
        found
            .map(|thread| serde_json::to_value(thread).map(Stored).map_err(die))
            .transpose()
    }

    /// Writes the runtime row of the thread, unless it has one.
    async fn runtime(
        &self,
        thread_id: &str,
        thread: &Thread,
        recorded: &Recorded,
        worktree: Option<&Worktree>,
    ) -> Result<(), RpcError> {
        let driver = source_name(thread.source);
        let native = native_id(thread, recorded);
        let cursor = match thread.source {
            Source::ClaudeAgent => json!({ "threadId": thread_id, "resume": thread.session_id }),
            Source::Codex | Source::Pi => json!({ "threadId": native }),
        };
        let cwd = worktree.map_or(self.project.root.as_str(), |at| at.path.as_str());
        let payload = json!({ "cwd": cwd });
        let row = (
            thread_id.to_owned(),
            recorded.instance.clone(),
            thread.updated_at.clone(),
            talia_json::stringify(&cursor),
            talia_json::stringify(&payload),
        );
        let written = self.ports.projects.store().write(move |tx| {
            tx.execute(
                "INSERT INTO provider_session_runtime (
                   thread_id, provider_name, provider_instance_id, adapter_key, runtime_mode,
                   status, last_seen_at, resume_cursor_json, runtime_payload_json
                 ) VALUES (?1, ?2, ?3, ?2, ?4, 'stopped', ?5, ?6, ?7)
                 ON CONFLICT (thread_id) DO NOTHING",
                params![row.0, driver, row.1, RUNTIME_MODE, row.2, row.3, row.4],
            )?;
            Ok::<_, talia_store::Error>(())
        });
        written.await.map_err(die)
    }

    /// Writes down which file the thread holds (`recordImportedTranscript`).
    async fn record(&self, thread_id: &str, recorded: &Recorded) -> Result<(), RpcError> {
        let (thread, source) = (
            thread_id.to_owned(),
            talia_json::stringify(&recorded_json(recorded)),
        );
        let written = self.ports.projects.store().write(move |tx| {
            tx.execute(RECORD, params![thread, source])?;
            Ok::<_, talia_store::Error>(())
        });
        written.await.map_err(die)
    }

    async fn write(&self, write: Write) -> Result<bool, RpcError> {
        let sink = self.ports.sink.get().ok_or_else(|| die("no event log"))?;
        let written = sink.write(write).await.map_err(die)?;
        Ok(written.committed && !written.events.is_empty())
    }

    /// The same events under ids of their own, for a slot that was written
    /// before.
    fn renamed(&self, events: Vec<Event>) -> Vec<Event> {
        let env = self.ports.projects.env();
        events
            .into_iter()
            .map(|event| event.draft.with_id(env.event_id()))
            .collect()
    }

    /// A thread of an earlier import takes the messages that are new in its
    /// transcript.
    async fn refresh(
        &self,
        thread_id: &str,
        thread: &Thread,
        recorded: &Recorded,
        worktree: Option<&Worktree>,
    ) -> Result<Took, RpcError> {
        let id = thread_id.try_into().map_err(die)?;
        let _lock = match self.ports.dispatcher.get() {
            Some(dispatcher) => Some(dispatcher.lock_thread(&id).await),
            None => None,
        };
        let reads = self.ports.reads.get().ok_or_else(|| die("no reads"))?;
        let fields = [RecordField::Messages, RecordField::Runs];
        let records = reads
            .thread_records(&id, &fields, RecordFilter::default())
            .await
            .map_err(die)?;
        let locked = Stored(serde_json::to_value(&records.thread).map_err(die)?);
        if locked.deleted() || !locked.imported() {
            return Ok(Took::No);
        }
        let stored = records
            .messages
            .iter()
            .map(|message| serde_json::to_value(message).map_err(die))
            .collect::<Result<Vec<_>, _>>()?;
        let role = |message: &Message| match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
        };
        let same = |stored: &Value, message: &Message| {
            stored["role"] == role(message) && stored["text"] == message.text.as_str()
        };
        let mut changed = Vec::new();
        for (index, message) in thread.messages.iter().enumerate() {
            if !stored.get(index).is_some_and(|held| same(held, message)) {
                changed.extend(message_events(thread_id, index, message)?);
            }
        }
        if !(changed.is_empty() && stored.len() == thread.messages.len()) {
            if !records.runs.is_empty() {
                // Turns run here move messages against the window of the
                // transcript, so they are matched by what they say.
                let mut unmatched: HashMap<(&str, &str), usize> = HashMap::new();
                for held in &stored {
                    let key = (
                        held["role"].as_str().unwrap_or_default(),
                        held["text"].as_str().unwrap_or_default(),
                    );
                    *unmatched.entry(key).or_default() += 1;
                }
                let holds_all = thread.messages.iter().all(|message| {
                    let left = unmatched.get_mut(&(role(message), message.text.as_str()));
                    match left {
                        Some(left) if *left > 0 => {
                            *left -= 1;
                            true
                        }
                        _ => false,
                    }
                });
                return Ok(if holds_all { Took::Nothing } else { Took::No });
            }
            if stored.len() > thread.messages.len() {
                return Ok(Took::No);
            }
            let mut events = Vec::new();
            if thread.omitted > 0 {
                let at = locked.0["createdAt"].as_str().unwrap_or_default();
                events.push(truncated(thread_id, at, thread.omitted)?);
            }
            events.extend(changed);
            let events = self.renamed(events);
            self.write(Write {
                events,
                ..Write::default()
            })
            .await?;
        }
        self.runtime(thread_id, thread, recorded, worktree).await?;
        self.record(thread_id, recorded).await?;
        Ok(Took::Kept)
    }

    /// The thread as its transcript alone: a new one, or one that was deleted.
    async fn create(
        &self,
        thread_id: &str,
        thread: &Thread,
        recorded: &Recorded,
        worktree: Option<&Worktree>,
        deleted: bool,
    ) -> Result<Took, RpcError> {
        let driver = source_name(thread.source);
        let instance = recorded.instance.as_str();
        let native = native_id(thread, recorded);
        let provider_thread_id = derive::provider_thread(
            &driver.try_into().map_err(die)?,
            Some(&instance.try_into().map_err(die)?),
            &native,
        );
        let provider_thread_id = provider_thread_id.to_string();
        let model = thread
            .model
            .clone()
            .unwrap_or_else(|| default_model(thread.source).to_owned());
        let title = match talia_prims::js::trim(&thread.title) {
            "" => "Untitled thread",
            _ => thread.title.as_str(),
        };
        let (created, updated) = (&thread.created_at, &thread.updated_at);
        let app = json!({
            "createdBy": "system",
            "creationSource": "server",
            "id": thread_id,
            "projectId": self.project.id,
            "title": title,
            "providerInstanceId": instance,
            "modelSelection": { "instanceId": instance, "model": model },
            "runtimeMode": RUNTIME_MODE,
            "interactionMode": "default",
            "branch": worktree.and_then(|at| at.branch.as_ref()),
            "worktreePath": worktree.map(|at| at.path.as_str()),
            "linkedPullRequest": null,
            "branchPullRequest": null,
            "activeProviderThreadId": provider_thread_id,
            "historyOrigin": "v1_import",
            "lineage": {
                "parentThreadId": null,
                "relationshipToParent": null,
                "rootThreadId": thread_id,
            },
            "forkedFrom": null,
            "createdAt": created,
            "updatedAt": updated,
            "archivedAt": null,
            "settledOverride": "settled",
            "settledAt": updated,
            "unsettledAt": null,
            "snoozedUntil": null,
            "snoozedAt": null,
            "pinnedAt": null,
            "pinOrderKey": null,
            "activeOrderKey": null,
            "lastVisitedAt": null,
            "deletedAt": null,
        });
        let provider_thread = json!({
            "id": provider_thread_id,
            "driver": driver,
            "providerInstanceId": instance,
            "providerSessionId": null,
            "appThreadId": thread_id,
            "ownerNodeId": null,
            "nativeThreadRef": { "driver": driver, "nativeId": native, "strength": "strong" },
            "nativeConversationHeadRef": null,
            "status": "idle",
            "firstRunOrdinal": null,
            "lastRunOrdinal": null,
            "handoffIds": [],
            "forkedFrom": null,
            "pendingBackgroundTasks": [],
            "createdAt": created,
            "updatedAt": updated,
        });
        let owner: ProviderThread = serde_json::from_value(provider_thread.clone()).map_err(die)?;
        let mut first = event(
            format!("{PREFIX}:thread:{thread_id}:created"),
            thread_id,
            created,
            "thread.created",
            app,
        )?;
        first.draft.provider_instance_id = Some(instance.try_into().map_err(die)?);
        let mut events = vec![first];
        if thread.omitted > 0 {
            events.push(truncated(thread_id, created, thread.omitted)?);
        }
        for (index, message) in thread.messages.iter().enumerate() {
            events.extend(message_events(thread_id, index, message)?);
        }
        let mut last = event(
            format!("{PREFIX}:provider-thread:{provider_thread_id}"),
            thread_id,
            updated,
            "provider-thread.updated",
            provider_thread,
        )?;
        last.draft.driver = Some(driver.try_into().map_err(die)?);
        last.draft.provider_instance_id = Some(instance.try_into().map_err(die)?);
        events.push(last);
        let write = |events| Write {
            events,
            unless_native_thread_owned: Some(Box::new(owner)),
            ..Write::default()
        };
        let committed = if deleted {
            let id = thread_id.try_into().map_err(die)?;
            let _lock = match self.ports.dispatcher.get() {
                Some(dispatcher) => Some(dispatcher.lock_thread(&id).await),
                None => None,
            };
            let purge = self.ports.purge.get().ok_or_else(|| die("no purge"))?;
            purge.purge_deleted_thread(&id).await.map_err(die)?;
            // The purge leaves a thread that a fork still shows or that queued
            // teardown still reads; only a tombstone may be brought back.
            let kept = self.thread(thread_id).await?;
            let tombstone = kept.is_some_and(|kept| kept.deleted() && kept.0["title"] == TOMBSTONE);
            if !tombstone {
                return Ok(Took::No);
            }
            // The tombstone keeps the first creation event and its id.
            self.write(write(self.renamed(events))).await?
        } else {
            self.write(write(events)).await?
        };
        if !committed {
            return Ok(Took::Nothing);
        }
        self.runtime(thread_id, thread, recorded, worktree).await?;
        self.record(thread_id, recorded).await?;
        Ok(Took::Yes)
    }

    async fn take(
        &self,
        thread_id: &str,
        thread: &Thread,
        recorded: &Recorded,
        worktree: Option<&Worktree>,
    ) -> Result<Took, RpcError> {
        if thread.source == Source::ClaudeAgent && !is_claude_session(&thread.session_id) {
            return Err(die(format!(
                "Session '{}' from 'claudeAgent' cannot be resumed.",
                thread.session_id
            )));
        }
        let existing = self.thread(thread_id).await?;
        if let Some(existing) = &existing {
            if existing.project() != self.project.id {
                return Err(die(format!(
                    "Imported thread '{thread_id}' belongs to another project"
                )));
            }
            if !existing.imported() {
                return Err(die(format!(
                    "Imported thread '{thread_id}' already contains non-imported activity."
                )));
            }
        }
        match existing {
            Some(existing) if !existing.deleted() => {
                self.refresh(thread_id, thread, recorded, worktree).await
            }
            existing => {
                let deleted = existing.is_some();
                self.create(thread_id, thread, recorded, worktree, deleted)
                    .await
            }
        }
    }

    async fn outcome(&mut self, outcome: Outcome) {
        let thread_id =
            |recorded: &Recorded| format!("import:{}:{}", recorded.instance, recorded.session_id);
        match outcome {
            Outcome::Skipped => self.skipped += 1,
            Outcome::Already(recorded) => {
                self.imported.insert(thread_id(&recorded));
            }
            Outcome::Duplicate(recorded) => {
                let id = thread_id(&recorded);
                if self.imported.contains(&id)
                    && let Err(error) = self.record(&id, &recorded).await
                {
                    tracing::warn!(%error, "could not record an imported transcript");
                }
            }
            Outcome::Importable {
                thread,
                recorded,
                worktree,
            } => {
                let id = thread_id(&recorded);
                match self.take(&id, &thread, &recorded, worktree.as_ref()).await {
                    Ok(Took::Yes) => {
                        self.imported.insert(id);
                        self.count += 1;
                    }
                    Ok(Took::Kept) => {
                        self.imported.insert(id);
                    }
                    Ok(Took::Nothing) => {}
                    Ok(Took::No) => self.skipped += 1,
                    Err(error) => {
                        tracing::warn!(%error, "could not import an agent session");
                        self.skipped += 1;
                    }
                }
            }
        }
    }

    /// The transcripts that threads of this project hold already. A deleted
    /// thread's are read again.
    async fn completed(&self) -> Result<Vec<Recorded>, RpcError> {
        let rows = self.ports.projects.store().read(|connection| {
            connection.all::<Runtime>(
                "SELECT thread_id, runtime_payload_json FROM provider_session_runtime
                 ORDER BY last_seen_at, thread_id",
                [],
            )
        });
        let rows = rows.await.map_err(|error| unread("read-projects", error))?;
        let mut completed = Vec::new();
        for row in rows {
            let payload: Value = serde_json::from_str(&row.payload).unwrap_or_default();
            let Some(entries) = payload["importedTranscripts"].as_array() else {
                continue;
            };
            let Some(entries) = entries.iter().map(recorded).collect::<Option<Vec<_>>>() else {
                continue;
            };
            if entries.is_empty() {
                continue;
            }
            let thread = self.thread(&row.thread).await;
            let thread = thread.map_err(|error| unread("read-projects", format!("{error:?}")))?;
            if thread.is_some_and(|at| at.project() == self.project.id && !at.deleted()) {
                completed.extend(entries);
            }
        }
        Ok(completed)
    }
}

fn native_id(thread: &Thread, recorded: &Recorded) -> String {
    // Pi resumes by the session's file; its id only names the thread.
    match thread.source {
        Source::Pi => recorded.identity.path.clone(),
        Source::ClaudeAgent | Source::Codex => thread.session_id.clone(),
    }
}

/// `appendImportedTranscript`: the source takes the place of an earlier one of
/// the same account and file.
const RECORD: &str = "
WITH current_runtime AS (
  SELECT CASE
    WHEN json_valid(runtime_payload_json) THEN CASE
      WHEN json_type(runtime_payload_json) = 'object' THEN runtime_payload_json
      ELSE '{}'
    END
    ELSE '{}'
  END AS payload
  FROM provider_session_runtime
  WHERE thread_id = ?1
)
UPDATE provider_session_runtime
SET runtime_payload_json = (
  SELECT json_set(
    payload,
    '$.importedTranscripts',
    json((
      SELECT json_group_array(json(value))
      FROM (
        SELECT value
        FROM json_each(CASE
          WHEN json_type(payload, '$.importedTranscripts') = 'array'
          THEN json_extract(payload, '$.importedTranscripts')
          ELSE '[]'
        END)
        WHERE CASE
          WHEN type = 'object' THEN
            json_extract(value, '$.providerInstanceId')
              IS NOT json_extract(?2, '$.providerInstanceId')
            OR json_extract(value, '$.filePath') IS NOT json_extract(?2, '$.filePath')
          ELSE 0
        END
        UNION ALL
        SELECT ?2 AS value
      )
    ))
  )
  FROM current_runtime
)
WHERE thread_id = ?1";

/// How often an import says how far it is.
const PROGRESS_EVERY_MS: i64 = 250;

/// The conversations an import has handled, told to the client that watches
/// it.
struct Progress<'a> {
    sink: &'a mut dyn RpcSink,
    told_at: Option<i64>,
}

impl Progress<'_> {
    /// A client that went away ends the import.
    async fn report(&mut self, handled: u64, now: i64) -> Result<(), RpcError> {
        if self.told_at.is_some_and(|at| now - at < PROGRESS_EVERY_MS) {
            return Ok(());
        }
        self.told_at = Some(now);
        let event = json!({"type": "progress", "processedCount": handled});
        let sent = self.sink.send(vec![event]).await;
        sent.map_err(|_| RpcError::Interrupted)
    }
}

/// `agentSessions.importWithProgress`: the same import, told as it goes, its
/// counts last.
pub(crate) async fn stream(
    ports: Ports,
    payload: Value,
    sink: &mut dyn RpcSink,
) -> Result<(), RpcError> {
    let mut progress = Progress {
        sink,
        told_at: None,
    };
    let result = run(ports, payload, Some(&mut progress)).await?;
    let event = json!({"type": "complete", "result": result});
    let sent = progress.sink.send(vec![event]).await;
    sent.map_err(|_| RpcError::Interrupted)
}

/// `agentSessions.import`.
pub(crate) async fn answer(ports: Ports, payload: Value) -> Result<Value, RpcError> {
    run(ports, payload, None).await
}

async fn run(
    ports: Ports,
    payload: Value,
    mut progress: Option<&mut Progress<'_>>,
) -> Result<Value, RpcError> {
    let wanted = payload["projectId"].as_str().unwrap_or_default().to_owned();
    let active = ports.projects.store().read(rows::active).await;
    let active = active.map_err(|error| unread("read-projects", error))?;
    let project = active
        .into_iter()
        .find(|row| row.project_id == wanted)
        .map(|row| Project {
            id: row.project_id,
            root: row.workspace_root,
        });
    let Some(project) = project else {
        return Err(refused("AgentSessionImportProjectNotFoundError", &wanted));
    };
    if let Some(expected) = payload["expectedWorkspaceRoot"].as_str() {
        let comparable = |path: &str| {
            let trimmed = talia_prims::js::trim(path);
            let cut = trimmed.trim_end_matches('/');
            if cut.is_empty() { trimmed } else { cut }.to_owned()
        };
        if comparable(&project.root) != comparable(expected) {
            return Err(refused("AgentSessionImportProjectChangedError", &wanted));
        }
    }
    let root = project.root.clone();
    let mut import = Import {
        ports,
        project,
        imported: HashSet::new(),
        count: 0,
        skipped: 0,
    };
    let completed = import.completed().await?;
    let accounts = import
        .ports
        .settings
        .get()
        .map_or_else(Default::default, |settings| {
            settings.current().provider_instances.clone()
        });
    let (places, _) = import.ports.projects.places();
    let now = import.ports.projects.env().clock.now_millis();
    let root = resolve("/", &expand_home(&root, &places.home));
    let mut sessions = tokio::task::spawn_blocking(move || {
        Sessions::prepare(&places, &accounts, &root, completed, now)
    })
    .await
    .map_err(die)?;
    loop {
        // One session is read and stored before the next is read.
        let (left, outcome) = tokio::task::spawn_blocking(move || {
            let outcome = sessions.next();
            (sessions, outcome)
        })
        .await
        .map_err(die)?;
        sessions = left;
        let Some(outcome) = outcome else { break };
        import.outcome(outcome).await;
        if let Some(progress) = &mut progress {
            let handled = import.count + import.skipped;
            let now = import.ports.projects.env().clock.now_millis();
            progress.report(handled, now).await?;
        }
    }
    Ok(json!({ "importedCount": import.count, "skippedCount": import.skipped }))
}
