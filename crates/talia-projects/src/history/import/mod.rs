//! `agentSessions.import` (`project/AgentSessionImporter.ts`): the recent
//! sessions of Claude, Codex and Pi in a project's folder, each as a settled
//! thread that a message takes up again in the agent's own session.
//!
//! `agentSessions.importChosen` is talia's own: the sessions a person chose
//! from the list (`history/list.rs`), whatever their age and with all that was
//! said, and an answer that says what became of each.
//!
//! The session files are another program's: they are only ever opened for
//! reading.

mod held;
mod native;
pub(super) mod opening;
mod parse;
mod read;
mod record;
pub(super) mod select;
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
use talia_rules::TurnItemFields as _;
use talia_store::rusqlite::params;
use talia_store::{FromRow, Query as _};

pub(super) use self::held::Held;
pub(crate) use self::native::Native;
use self::parse::{Message, Role, Thread};
use self::read::Identity;
use self::select::{Choice, Outcome, Recorded, Sessions, Worktree};
use crate::paths::{expand_home, resolve};
use crate::rows;
use crate::service::Projects;

const PREFIX: &str = "agent-session-import:v2";
const RUNTIME_MODE: &str = "full-access";
/// What a deleted thread whose content is gone is called.
const TOMBSTONE: &str = "Deleted thread";

/// Why a session was not brought in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    Gone,
    Changed,
    Unreadable,
    TooLarge,
    /// More than upstream takes at once.
    TooMany,
    PartMissing,
    /// It ran in another folder than the one it was listed under.
    Elsewhere,
    Nothing,
    /// Claude takes up no session of this name.
    BadId,
    /// Its thread was gone on with here.
    WentOnHere,
    /// Its thread is here, in another project.
    OtherProject,
    /// Its thread was deleted, and another still shows it.
    Deleted,
    Failed,
}

impl Why {
    fn words(self) -> &'static str {
        match self {
            Self::Gone => "Its file is not there any more.",
            Self::Changed => "It was being written to. Try again once its agent is done.",
            Self::Unreadable => "Its file cannot be read.",
            Self::TooLarge | Self::TooMany => "It is too large.",
            Self::PartMissing => "It goes on from another session whose file is not there.",
            Self::Elsewhere => "It ran in another folder.",
            Self::Nothing => "There is no conversation in it.",
            Self::BadId => "Claude Code cannot take it up again.",
            Self::WentOnHere => {
                "Its thread went on in talia, so what was added elsewhere cannot be put into it."
            }
            Self::OtherProject => "Its thread is in another project already.",
            Self::Deleted => "Its thread was deleted here and cannot be brought back.",
            Self::Failed => "It could not be saved. The server's log says why.",
        }
    }
}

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

fn truncated_id(thread: &str) -> String {
    format!("{PREFIX}:history-truncated:{thread}")
}

/// The notice that only the latest messages came along.
fn truncated(thread: &str, at: &str, omitted: usize) -> Result<Event, RpcError> {
    let were = if omitted == 1 {
        "message was"
    } else {
        "messages were"
    };
    let words = format!(
        "{omitted} earlier {were} not imported. This thread keeps the first user message and the most recent history. The original session transcript is unchanged."
    );
    notice(thread, at, &words)
}

/// What takes the place of that notice when the rest came later.
fn whole_now(thread: &str, at: &str) -> Result<Event, RpcError> {
    notice(thread, at, "The whole history of the session is here.")
}

fn notice(thread: &str, at: &str, words: &str) -> Result<Event, RpcError> {
    let id = truncated_id(thread);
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
        "message": words,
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
    /// What threads here hold, for sessions that were chosen.
    held: Option<Held>,
    /// The threads of this run that hold their transcript.
    imported: HashSet<String>,
    count: u64,
    /// Threads of an earlier import that have what is new in their transcript.
    continued: u64,
    /// Sessions that a thread here holds already.
    here: u64,
    /// The file, what it is called where that is known, and why.
    skipped: Vec<(String, Option<String>, Why)>,
}

/// What came of one session: it was taken, there was nothing to take, or it
/// could not be.
enum Took {
    /// Made, or made anew: the only one counted as imported.
    Yes,
    /// An earlier import's thread holds the transcript now.
    Kept,
    Nothing,
    No(Why),
}

/// How a session did not come.
enum Refused {
    Because(Why),
    Failed(RpcError),
}

impl From<RpcError> for Refused {
    fn from(error: RpcError) -> Self {
        Self::Failed(error)
    }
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
        let fields = [
            RecordField::Messages,
            RecordField::Runs,
            RecordField::TurnItems,
        ];
        let records = reads
            .thread_records(&id, &fields, RecordFilter::default())
            .await
            .map_err(die)?;
        let locked = Stored(serde_json::to_value(&records.thread).map_err(die)?);
        if locked.deleted() || !locked.imported() {
            return Ok(Took::No(Why::WentOnHere));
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
                return Ok(match holds_all {
                    true => Took::Nothing,
                    false => Took::No(Why::WentOnHere),
                });
            }
            if stored.len() > thread.messages.len() {
                return Ok(Took::No(Why::WentOnHere));
            }
            let mut events = Vec::new();
            let at = locked.0["createdAt"].as_str().unwrap_or_default();
            if thread.omitted > 0 {
                events.push(truncated(thread_id, at, thread.omitted)?);
            } else if { records.turn_items.iter() }
                .any(|item| item.id().as_str() == truncated_id(thread_id))
            {
                events.push(whole_now(thread_id, at)?);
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
                return Ok(Took::No(Why::Deleted));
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
    ) -> Result<Took, Refused> {
        if thread.source == Source::ClaudeAgent && !is_claude_session(&thread.session_id) {
            return Err(Refused::Because(Why::BadId));
        }
        let existing = self.thread(thread_id).await?;
        if let Some(existing) = &existing {
            if existing.project() != self.project.id {
                return Err(Refused::Because(Why::OtherProject));
            }
            if !existing.imported() {
                return Err(Refused::Because(Why::WentOnHere));
            }
        }
        let took = match existing {
            Some(existing) if !existing.deleted() => {
                self.refresh(thread_id, thread, recorded, worktree).await
            }
            existing => {
                let deleted = existing.is_some();
                self.create(thread_id, thread, recorded, worktree, deleted)
                    .await
            }
        };
        Ok(took?)
    }

    async fn outcome(&mut self, outcome: Outcome) {
        let thread_id =
            |recorded: &Recorded| format!("import:{}:{}", recorded.instance, recorded.session_id);
        match outcome {
            Outcome::Skipped { path, why } => self.skipped.push((path, None, why)),
            Outcome::Already(recorded) => {
                self.here += 1;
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
                let native = native_id(&thread, &recorded);
                if { self.held.as_ref() }.is_some_and(|held| held.is_own(&native)) {
                    self.here += 1;
                    return;
                }
                let id = thread_id(&recorded);
                let why = match self.take(&id, &thread, &recorded, worktree.as_ref()).await {
                    Ok(Took::Yes) => {
                        self.imported.insert(id);
                        self.count += 1;
                        return;
                    }
                    Ok(Took::Kept) => {
                        self.imported.insert(id);
                        self.continued += 1;
                        return;
                    }
                    Ok(Took::Nothing) => {
                        self.here += 1;
                        return;
                    }
                    Ok(Took::No(why)) | Err(Refused::Because(why)) => why,
                    Err(Refused::Failed(error)) => {
                        tracing::warn!(%error, "could not import an agent session");
                        Why::Failed
                    }
                };
                let path = recorded.identity.path;
                self.skipped.push((path, Some(thread.title), why));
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
    told(ports, payload, Choice::Recent, sink).await
}

/// `agentSessions.importChosen`, talia's own: the sessions of the project that
/// `sessions` names, as `agentSessions.list` names them.
pub(crate) async fn stream_chosen(
    ports: Ports,
    payload: Value,
    sink: &mut dyn RpcSink,
) -> Result<(), RpcError> {
    let named = payload["sessions"].as_array().into_iter().flatten();
    let chosen = named.filter_map(|one| one.as_str().map(str::to_owned));
    let choice = Choice::These(chosen.collect());
    told(ports, payload, choice, sink).await
}

async fn told(
    ports: Ports,
    payload: Value,
    choice: Choice,
    sink: &mut dyn RpcSink,
) -> Result<(), RpcError> {
    let mut progress = Progress {
        sink,
        told_at: None,
    };
    let result = run(ports, payload, choice, Some(&mut progress)).await?;
    let event = json!({"type": "complete", "result": result});
    let sent = progress.sink.send(vec![event]).await;
    sent.map_err(|_| RpcError::Interrupted)
}

/// `agentSessions.import`.
pub(crate) async fn answer(ports: Ports, payload: Value) -> Result<Value, RpcError> {
    run(ports, payload, Choice::Recent, None).await
}

async fn run(
    ports: Ports,
    payload: Value,
    choice: Choice,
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
    let chosen = matches!(choice, Choice::These(_));
    // Upstream's import looks for a thread of the same account only.
    let held = match chosen {
        true => Some(ports.projects.store().read(Held::read).await.map_err(die)?),
        false => None,
    };
    let root = project.root.clone();
    let mut import = Import {
        ports,
        project,
        held,
        imported: HashSet::new(),
        count: 0,
        continued: 0,
        here: 0,
        skipped: Vec::new(),
    };
    let completed = import.completed().await?;
    let accounts = super::accounts(&import.ports.settings);
    let (places, _) = import.ports.projects.places();
    let now = import.ports.projects.env().clock.now_millis();
    let root = resolve("/", &expand_home(&root, &places.home));
    let mut sessions = tokio::task::spawn_blocking(move || {
        Sessions::prepare(&places, &accounts, &root, completed, choice, now)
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
            let mut handled = import.count + import.skipped.len() as u64;
            if chosen {
                handled += import.here + import.continued;
            }
            let now = import.ports.projects.env().clock.now_millis();
            progress.report(handled, now).await?;
        }
    }
    if chosen {
        let skipped = { import.skipped.iter() }
            .map(|(path, title, why)| json!({ "id": path, "title": title, "why": why.words() }))
            .collect::<Vec<_>>();
        return Ok(json!({
            "importedCount": import.count,
            "continuedCount": import.continued,
            "hereCount": import.here,
            "skipped": skipped,
        }));
    }
    Ok(json!({ "importedCount": import.count, "skippedCount": import.skipped.len() }))
}
