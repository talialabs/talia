//! Which threads work on which issues: the two commands that say so
//! (`Orchestrator.ts`) and `issues.linkedThreads` (`linkedThreads.ts`).

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2CommandThreadIssueLink as LinkCommand, ThreadIssueLink, TrimmedNonEmptyString,
};
use talia_kernel::{CommandHandler, Decide, DispatchError, ReadError, cause};
use talia_model::{ClientCommand, Command, EventBody, EventDraft, Thread, ThreadId, Timestamp};
use talia_store::{Error, Store};

use crate::error::IssueError;

/// The commands this handler decides.
pub(crate) const TYPES: [&str; 2] = ["thread.issue.link", "thread.issue.unlink"];

/// Decides [`TYPES`].
pub struct IssueCommands;

/// An issue as two links compare it (`threadIssueKeyOf`): the tracker as
/// written, the rest without case or surrounding space.
#[derive(Clone, PartialEq, Eq)]
struct Key {
    tracker: String,
    host: String,
    scope: String,
    key: String,
}

impl Key {
    fn new(tracker: &str, host: &str, scope: &str, key: &str) -> Self {
        let folded = |text: &str| talia_prims::js::trim(text).to_lowercase();
        Self {
            tracker: tracker.to_owned(),
            host: folded(host),
            scope: folded(scope),
            key: folded(key),
        }
    }

    fn of(link: &ThreadIssueLink) -> Self {
        Self::new(
            link.tracker.as_str(),
            link.host.as_str(),
            link.scope.as_str(),
            link.key.as_str(),
        )
    }
}

fn refuse(cx: &Decide<'_>, command: &Command, why: impl Into<String>) -> DispatchError {
    cx.fail(command, cause(why.into()))
}

fn unbuilt(cx: &Decide<'_>, command: &Command) -> DispatchError {
    let why = format!("{} is not available on this server yet", command.kind());
    refuse(cx, command, why)
}

async fn load_thread(cx: &Decide<'_>, thread_id: &ThreadId) -> Result<Thread, DispatchError> {
    let found = cx
        .reads
        .find_thread(thread_id)
        .await
        .and_then(|thread| thread.ok_or_else(|| ReadError::NotFound(thread_id.clone())));
    found.map_err(|error| DispatchError::Projection {
        thread_id: thread_id.clone(),
        cause: Some(cause(error)),
    })
}

/// The thread with the link added at the end; one it has stays as it is.
fn link(mut thread: Thread, wanted: &LinkCommand, now: Timestamp) -> Option<Thread> {
    let key = Key::new(
        wanted.tracker.as_str(),
        wanted.host.as_str(),
        wanted.scope.as_str(),
        wanted.key.as_str(),
    );
    let mut links = thread.issues.clone().flatten().unwrap_or_default();
    if links.iter().any(|link| Key::of(link) == key) {
        return Some(thread);
    }
    let text = |text: &str| TrimmedNonEmptyString::new(talia_prims::js::trim(text)).ok();
    links.push(ThreadIssueLink {
        tracker: wanted.tracker.clone(),
        host: text(&wanted.host.as_str().to_lowercase())?,
        scope: wanted.scope.clone(),
        key: wanted.key.clone(),
        project_id: wanted.project_id.clone(),
        url: wanted.url.clone(),
        source: wanted.source,
        linked_at: now.to_string(),
        display_key: wanted.display_key.clone(),
        title: wanted.title.clone(),
    });
    thread.issues = Some(Some(links));
    thread.updated_at = now;
    Some(thread)
}

/// The thread without the link; one that does not have it stays as it is.
fn unlink(mut thread: Thread, key: &Key, now: Timestamp) -> Thread {
    let mut links = thread.issues.clone().flatten().unwrap_or_default();
    let held = links.len();
    links.retain(|link| Key::of(link) != *key);
    if links.len() < held {
        thread.issues = Some(Some(links));
        thread.updated_at = now;
    }
    thread
}

#[async_trait]
impl CommandHandler for IssueCommands {
    async fn decide(&self, cx: &mut Decide<'_>, command: &Command) -> Result<(), DispatchError> {
        let Command::Client(client) = command else {
            return Err(unbuilt(cx, command));
        };
        let thread_id = command.thread_id().clone();
        let thread = load_thread(cx, &thread_id).await?;
        if thread.deleted_at.is_some() {
            let why = format!("Thread {thread_id} is deleted.");
            return Err(refuse(cx, command, why));
        }
        let now = cx.now();
        let updated = match client.as_ref() {
            ClientCommand::ThreadIssueLink(wanted) => {
                let added = link(thread, wanted, now);
                added.ok_or_else(|| refuse(cx, command, "The issue names no host."))?
            }
            ClientCommand::ThreadIssueUnlink(unwanted) => {
                let key = Key::new(
                    unwanted.tracker.as_str(),
                    unwanted.host.as_str(),
                    unwanted.scope.as_str(),
                    unwanted.key.as_str(),
                );
                unlink(thread, &key, now)
            }
            _ => return Err(unbuilt(cx, command)),
        };
        let instance = updated.provider_instance_id.clone();
        let body = EventBody::ThreadIssueSynced(Box::new(updated));
        cx.emit(EventDraft::new(thread_id, now, body).instance(instance));
        Ok(())
    }
}

const LINKS: &str = "
SELECT t.thread_id, t.project_id, t.title, t.archived_at,
  (json_extract(t.payload_json, '$.settledAt') IS NOT NULL
    OR json_extract(t.payload_json, '$.settledOverride') IS 'settled') AS settled,
  json_extract(link.value, '$.tracker'),
  json_extract(link.value, '$.host'),
  json_extract(link.value, '$.scope'),
  json_extract(link.value, '$.key')
FROM orchestration_v2_projection_threads AS t
JOIN json_each(t.payload_json, '$.issues') AS link
WHERE t.deleted_at IS NULL
  AND (CASE WHEN json_valid(t.payload_json)
       THEN json_type(t.payload_json, '$.issues[0]')
       END) IS NOT NULL
  AND CASE
    WHEN ?1 = 1 OR lower(json_extract(link.value, '$.key')) = ?2
    THEN json_extract(t.payload_json, '$.lineage.sideChat') IS NOT 1
    ELSE 0
  END
ORDER BY t.updated_at DESC, t.thread_id ASC";

/// The threads an issue is linked to, the last changed first.
pub async fn linked_threads(
    store: &Store,
    tracker: &str,
    host: &str,
    scope: &str,
    key: &str,
) -> Result<Value, IssueError> {
    let wanted = Key::new(tracker, host, scope, key);
    let read = store.read(move |conn| -> Result<Vec<(String, Value)>, Error> {
        let mut statement = conn.prepare(LINKS)?;
        // SQLite lowers ASCII only; another key is compared here alone.
        let any = !wanted.key.is_ascii();
        let mut rows = statement.query(rusqlite::params![any, wanted.key])?;
        let mut threads: Vec<(String, Value)> = Vec::new();
        while let Some(row) = rows.next()? {
            let text = |index| row.get::<_, Option<String>>(index);
            let (Some(tracker), Some(host), Some(scope), Some(key)) =
                (text(5)?, text(6)?, text(7)?, text(8)?)
            else {
                continue;
            };
            if Key::new(&tracker, &host, &scope, &key) != wanted {
                continue;
            }
            let id: String = row.get(0)?;
            if threads.iter().any(|(held, _)| *held == id) {
                continue;
            }
            let thread = json!({
                "id": id,
                "projectId": row.get::<_, String>(1)?,
                "title": row.get::<_, String>(2)?,
                "archivedAt": row.get::<_, Option<String>>(3)?,
                "settled": row.get::<_, bool>(4)?,
            });
            threads.push((id, thread));
        }
        Ok(threads)
    });
    let threads = read
        .await
        .map_err(|_| IssueError::operation("linkedThreads", "Could not load linked threads."))?;
    let threads: Vec<Value> = threads.into_iter().map(|(_, thread)| thread).collect();
    Ok(json!({ "threads": threads }))
}
