//! The threads a shell leaves out, and lookups by id (`ws.ts` 3018 and
//! 3597-3775, `ProjectionStore.ts` `listOlderSettledThreads`).

use std::collections::HashMap;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_app::{Registry, RpcError, RpcRequest};
use talia_contracts::{
    OrchestrationV2GetArchivedShellSnapshotInput, OrchestrationV2GetOlderSettledThreadsInput,
    OrchestrationV2GetThreadFamilyInput, OrchestrationV2GetThreadTitlesInput,
};
use talia_store::rusqlite::{Connection, params_from_iter};

use crate::feature::Services;
use crate::read::{self, Location, Select};
use crate::stream::snapshot_error;
use crate::{Form, ReadError, SCHEMA_VERSION, Shell, ShellReader, object, values};

fn form(compact_shell: Option<bool>, compact_ids: Option<bool>) -> Form {
    Form {
        compact_shell: compact_shell == Some(true),
        compact_ids: compact_ids == Some(true),
    }
}

/// Upstream's statement, with the project list as one parameter.
fn older_settled(by_project: bool) -> String {
    let index = match by_project {
        true => "orchestration_v2_projection_threads_project_settled_idx",
        false => "orchestration_v2_projection_threads_active_shell_idx",
    };
    let indexed = |path: &str| {
        format!(
            "CASE WHEN json_valid(t.payload_json) \
             THEN json_extract(t.payload_json, '{path}') END"
        )
    };
    let root = indexed("$.lineage.rootThreadId");
    let field = |path: &str| {
        format!(
            "CASE WHEN {root} IS NULL THEN json_extract(t.payload_json, '{path}') \
             ELSE {} END",
            indexed(path)
        )
    };
    let projects = match by_project {
        true => "AND t.project_id IN (SELECT value FROM json_each(?3))",
        false => "",
    };
    format!(
        "WITH older AS (
           SELECT t.thread_id, t.project_id,
             {settled} AS settled_at,
             {environment} AS delegated_from_environment_id,
             {thread} AS delegated_from_thread_id
           FROM orchestration_v2_projection_threads t INDEXED BY {index}
           WHERE t.deleted_at IS NULL
             AND t.archived_at IS NULL
             AND {relationship} IS NOT 'subagent'
             AND {side_chat} IS NOT 1
             AND {settled_override} = 'settled'
             {projects}
         )",
        settled = field("$.settledAt"),
        environment = field("$.delegatedFrom.environmentId"),
        thread = field("$.delegatedFrom.threadId"),
        relationship = field("$.lineage.relationshipToParent"),
        side_chat = field("$.lineage.sideChat"),
        settled_override = field("$.settledOverride"),
    )
}

struct Page {
    ids: Vec<String>,
    counts: Vec<Value>,
}

/// The threads settled before a cursor, newest first; with a limit of 0 only
/// how many each project has.
fn older_page(
    conn: &Connection,
    input: &OrchestrationV2GetOlderSettledThreadsInput,
) -> Result<Page, ReadError> {
    let projects = input
        .project_ids
        .as_ref()
        .map(talia_json::to_string)
        .transpose()?;
    let cursor = input.before.thread_id.as_ref().map(ToString::to_string);
    let below = match cursor {
        None => "older.settled_at < ?1",
        Some(_) => "(older.settled_at < ?1 OR (older.settled_at = ?1 AND older.thread_id > ?2))",
    };
    let listed = format!(
        "{below} AND (older.delegated_from_environment_id IS NULL \
         OR older.delegated_from_thread_id IS NULL)"
    );
    let older = older_settled(projects.is_some());
    let sql = match input.limit {
        0 => format!(
            "{older} SELECT older.project_id, COUNT(*) FROM older
             WHERE {listed} GROUP BY older.project_id"
        ),
        limit => format!(
            "{older} SELECT older.thread_id, 0 FROM older
             WHERE {listed}
             ORDER BY older.settled_at DESC, older.thread_id ASC LIMIT {limit}"
        ),
    };
    // Numbered parameters: an unused ?2 still has to be bound.
    let mut params = vec![Some(input.before.settled_at.clone())];
    if projects.is_some() || cursor.is_some() {
        params.push(cursor);
    }
    params.extend(projects.map(Some));
    let mut statement = conn.prepare_cached(&sql)?;
    let rows = statement
        .query_map(params_from_iter(&params), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<talia_store::rusqlite::Result<Vec<_>>>()?;
    let mut page = Page {
        ids: Vec::new(),
        counts: Vec::new(),
    };
    for (id, count) in rows {
        match input.limit {
            0 => page.counts.push(json!({ "projectId": id, "count": count })),
            _ => page.ids.push(id),
        }
    }
    Ok(page)
}

/// `countArchivedThreadMessages`: the settled user and assistant messages of
/// each archived thread that has any. What it asks of a message is what the
/// store's `talia_messages_counted_idx` is made for.
const MESSAGE_COUNTS: &str = "SELECT message.thread_id, COUNT(*)
 FROM orchestration_v2_projection_messages AS message
 INNER JOIN orchestration_v2_projection_threads AS thread
   ON thread.thread_id = message.thread_id
 WHERE thread.archived_at IS NOT NULL
   AND thread.deleted_at IS NULL
   AND message.streaming = 0
   AND message.role IN ('user', 'assistant')
 GROUP BY message.thread_id";

fn message_counts(conn: &Connection) -> Result<HashMap<String, i64>, ReadError> {
    let mut statement = conn.prepare_cached(MESSAGE_COUNTS)?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<talia_store::rusqlite::Result<_>>()?)
}

impl ShellReader {
    async fn archived_snapshot(&self, form: Form) -> Result<Value, ReadError> {
        let select = Select {
            location: Some(Location::Archive),
            ..Select::default()
        };
        let (shells, sequence) = self
            .store
            .read(move |conn| {
                let mut shells = read::shells(conn, &select)?;
                // The redesign's archive page shows how long each thread is.
                let counts = message_counts(conn)?;
                for shell in &mut shells {
                    let count = counts.get(shell.id()).copied().unwrap_or(0);
                    shell.0.insert("messageCount".to_owned(), count.into());
                }
                Ok::<_, ReadError>((shells, read::latest_sequence(conn)?))
            })
            .await?;
        let (projects, _) = self.projects().await?;
        Ok(form.snapshot(object([
            ("schemaVersion", SCHEMA_VERSION.into()),
            ("snapshotSequence", sequence.into()),
            ("projects", projects.into()),
            ("threads", values(shells)),
        ])))
    }

    async fn shells_at_head(&self, select: Select) -> Result<(Vec<Shell>, i64), ReadError> {
        self.store
            .read(move |conn| {
                let shells = read::shells(conn, &select)?;
                Ok((shells, read::latest_sequence(conn)?))
            })
            .await
    }

    /// The active threads that share a thread's root.
    async fn thread_family(&self, thread_id: String, form: Form) -> Result<Value, ReadError> {
        let select = Select {
            family_of: Some(thread_id),
            ..Select::active()
        };
        let (shells, sequence) = self.shells_at_head(select).await?;
        Ok(form.snapshot(object([
            ("snapshotSequence", sequence.into()),
            ("threads", values(shells)),
        ])))
    }

    async fn thread_titles(&self, ids: Vec<String>) -> Result<Value, ReadError> {
        let titles = self
            .store
            .read(move |conn| read::titles(conn, &ids))
            .await?;
        Ok(Value::Object(titles))
    }

    async fn thread_link_metadata(&self, ids: Vec<String>) -> Result<Value, ReadError> {
        let found = self
            .store
            .read(move |conn| read::link_metadata(conn, &ids))
            .await?;
        Ok(Value::Object(found))
    }

    async fn older_settled_threads(
        &self,
        input: OrchestrationV2GetOlderSettledThreadsInput,
    ) -> Result<Value, ReadError> {
        let form = form(input.compact_shell, input.compact_ids);
        let (shells, counts, sequence) = self
            .store
            .read(move |conn| {
                let page = older_page(conn, &input)?;
                let mut shells = Vec::new();
                if !page.ids.is_empty() {
                    let select = Select {
                        ids: Some(page.ids.clone()),
                        ..Select::active()
                    };
                    let mut by_id: HashMap<String, Shell> = read::shells(conn, &select)?
                        .into_iter()
                        .map(|shell| (shell.id().to_owned(), shell))
                        .collect();
                    shells = page.ids.iter().filter_map(|id| by_id.remove(id)).collect();
                }
                Ok::<_, ReadError>((shells, page.counts, read::latest_sequence(conn)?))
            })
            .await?;
        Ok(form.snapshot(object([
            ("snapshotSequence", sequence.into()),
            ("threads", values(shells)),
            ("counts", counts.into()),
        ])))
    }
}

#[derive(Clone, Copy)]
enum Listing {
    Archived,
    Family,
    Titles,
    LinkMetadata,
    OlderSettled,
}

impl Listing {
    const ALL: [Self; 5] = [
        Self::Archived,
        Self::Family,
        Self::Titles,
        Self::LinkMetadata,
        Self::OlderSettled,
    ];

    fn method(self) -> &'static str {
        match self {
            Self::Archived => "orchestration.getArchivedShellSnapshot",
            Self::Family => "orchestration.getThreadFamily",
            Self::Titles => "orchestration.getThreadTitles",
            Self::LinkMetadata => "orchestration.getThreadLinkMetadata",
            Self::OlderSettled => "orchestration.getOlderSettledThreads",
        }
    }

    fn failure(self) -> &'static str {
        match self {
            Self::Archived => "Failed to load archived thread snapshot",
            Self::Family => "Failed to load the thread family",
            Self::Titles => "Failed to load thread titles",
            Self::LinkMetadata => "Failed to load thread link metadata",
            Self::OlderSettled => "Failed to load older settled threads",
        }
    }

    async fn answer(self, reader: ShellReader, payload: Value) -> Result<Value, RpcError> {
        fn decode<T: DeserializeOwned>(payload: Value) -> Result<T, RpcError> {
            serde_json::from_value(payload).map_err(|error| RpcError::Die(error.to_string()))
        }
        fn strings<T: ToString>(ids: &[T]) -> Vec<String> {
            ids.iter().map(ToString::to_string).collect()
        }
        let result = match self {
            Self::Archived => {
                let input: OrchestrationV2GetArchivedShellSnapshotInput = decode(payload)?;
                let form = form(input.compact_shell, input.compact_ids);
                reader.archived_snapshot(form).await
            }
            Self::Family => {
                let input: OrchestrationV2GetThreadFamilyInput = decode(payload)?;
                let form = form(input.compact_shell, input.compact_ids);
                reader
                    .thread_family(input.thread_id.to_string(), form)
                    .await
            }
            Self::Titles => {
                let input: OrchestrationV2GetThreadTitlesInput = decode(payload)?;
                reader.thread_titles(strings(&input.thread_ids)).await
            }
            Self::LinkMetadata => {
                let input: OrchestrationV2GetThreadTitlesInput = decode(payload)?;
                let ids = strings(&input.thread_ids);
                reader.thread_link_metadata(ids).await
            }
            Self::OlderSettled => reader.older_settled_threads(decode(payload)?).await,
        };
        result.map_err(|error| {
            tracing::warn!(%error, "{}", self.failure());
            snapshot_error(self.failure())
        })
    }
}

pub(crate) fn register(app: &mut Registry, services: &Services) {
    for listing in Listing::ALL {
        let services = services.clone();
        app.unary(listing.method(), move |request: RpcRequest| {
            listing.answer(services.reader(), request.payload)
        });
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use serde_json::Value;

    use super::*;

    /// Without it the archive of a large home reads each message's row.
    #[test]
    fn the_messages_are_counted_in_their_index() {
        let conn = talia_store::empty_at_head().unwrap();
        let mut plan = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {MESSAGE_COUNTS}"))
            .unwrap();
        let steps: Vec<String> = plan
            .query_map([], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let index = "talia_messages_counted_idx";
        assert!(steps.iter().any(|step| step.contains(index)), "{steps:?}");
    }

    /// `tests/upstream/message-counts.mjs` records what the redesign's query
    /// counts over these rows.
    #[test]
    fn an_archived_thread_counts_the_messages_upstream_counts() {
        let recorded: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/message-counts.json"
        ))
        .unwrap();
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE orchestration_v2_projection_threads
               (thread_id TEXT, archived_at TEXT, deleted_at TEXT);
             CREATE TABLE orchestration_v2_projection_messages
               (thread_id TEXT, role TEXT, streaming INTEGER);",
        )
        .unwrap();
        let at = |is: &Value| is.as_bool().unwrap().then_some("2026-01-01T00:00:00.000Z");
        for thread in recorded["threads"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO orchestration_v2_projection_threads VALUES (?1, ?2, ?3)",
                (thread[0].as_str().unwrap(), at(&thread[1]), at(&thread[2])),
            )
            .unwrap();
        }
        for message in recorded["messages"].as_array().unwrap() {
            conn.execute(
                "INSERT INTO orchestration_v2_projection_messages VALUES (?1, ?2, ?3)",
                (
                    message[0].as_str().unwrap(),
                    message[1].as_str().unwrap(),
                    message[2].as_i64().unwrap(),
                ),
            )
            .unwrap();
        }
        let counts = message_counts(&conn).unwrap();
        let counts: serde_json::Map<String, Value> = counts
            .into_iter()
            .map(|(thread, count)| (thread, count.into()))
            .collect();
        assert_eq!(Value::Object(counts), recorded["counts"]);
    }
}
