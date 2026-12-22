//! `pullRequests.linkedThreads`: the threads that have this pull request
//! linked (`linkedThreads.ts`).

use serde_json::{Value, json};
use talia_fold::{PullRequestKey, pull_request_key};
use talia_store::{Error, Store};

const LINKS: &str = "
SELECT t.thread_id, t.project_id, t.title, t.archived_at,
  (json_extract(t.payload_json, '$.settledAt') IS NOT NULL
    OR json_extract(t.payload_json, '$.settledOverride') IS 'settled') AS settled,
  json_extract(link.value, '$.host'),
  json_extract(link.value, '$.repository'),
  json_extract(link.value, '$.url')
FROM orchestration_v2_projection_threads AS t
JOIN json_each(t.payload_json, '$.pullRequests') AS link
WHERE t.deleted_at IS NULL
  AND (CASE WHEN json_valid(t.payload_json)
       THEN json_type(t.payload_json, '$.pullRequests[0]')
       END) IS NOT NULL
  AND CASE
    WHEN json_extract(link.value, '$.number') = ?1
      AND json_extract(link.value, '$.source') != 'stack-dismissed'
    THEN json_extract(t.payload_json, '$.lineage.sideChat') IS NOT 1
    ELSE 0
  END
ORDER BY t.updated_at DESC, t.thread_id ASC";

/// The threads linked to one pull request, the last changed first.
pub async fn linked_threads(
    store: &Store,
    host: &str,
    repository: &str,
    number: u64,
) -> Result<Value, Value> {
    let key = pull_request_key(host, repository, number, None);
    let read = store.read(move |conn| -> Result<Vec<(String, Value)>, Error> {
        let mut statement = conn.prepare(LINKS)?;
        let mut rows = statement.query([i64::try_from(number).unwrap_or(i64::MAX)])?;
        let mut threads: Vec<(String, Value)> = Vec::new();
        while let Some(row) = rows.next()? {
            if !matches(&key, row.get(5)?, row.get(6)?, row.get(7)?) {
                continue;
            }
            let id: String = row.get(0)?;
            let thread = json!({
                "id": id,
                "projectId": row.get::<_, String>(1)?,
                "title": row.get::<_, String>(2)?,
                "archivedAt": row.get::<_, Option<String>>(3)?,
                "settled": row.get::<_, bool>(4)?,
            });
            // Old links can name one pull request twice.
            match threads.iter_mut().find(|(held, _)| *held == id) {
                Some((_, held)) => *held = thread,
                None => threads.push((id, thread)),
            }
        }
        Ok(threads)
    });
    let threads = read.await.map_err(|_| {
        json!({
            "_tag": "PullRequestOperationError",
            "operation": "linkedThreads",
            "detail": "Could not load linked threads.",
        })
    })?;
    let threads: Vec<Value> = threads.into_iter().map(|(_, thread)| thread).collect();
    Ok(json!({ "threads": threads }))
}

fn matches(
    key: &PullRequestKey,
    host: Option<String>,
    repository: Option<String>,
    url: Option<String>,
) -> bool {
    let (Some(host), Some(repository)) = (host, repository) else {
        return false;
    };
    pull_request_key(&host, &repository, key.number, url.as_deref()) == *key
}
