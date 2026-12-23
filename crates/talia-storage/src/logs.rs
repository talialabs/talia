//! The provider logs of deleted threads (`deletedThreadProviderLogs` in
//! `storageCleanup.ts`). A thread's current log is never rotated away, so only
//! the row that says the thread was deleted says that the log may go.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_kernel::{Cause, Dispatcher, ThreadGuard, cause};
use talia_model::ThreadId;
use talia_provider_logs::thread_log_path;
use talia_store::Store;

/// The server's provider log, below the folder of the logs. Each thread has a
/// file beside it.
const PROVIDER_LOG: &str = "provider/events.log";
/// Of what belongs to no thread. An id of which nothing can name a file would
/// be given this one.
const NO_THREAD: &str = "provider/events._global.log";

/// A deleted thread of a log, and the thread it was made by.
#[derive(Clone, Debug)]
pub(crate) struct Owner {
    thread: String,
    parent: Option<String>,
}

/// By the name of the file below the folder of the logs, the deleted threads
/// whose log it is. A name that a thread which is not deleted has too is not
/// among them.
pub(crate) type Logs = BTreeMap<PathBuf, Vec<Owner>>;

pub(crate) async fn of_deleted(store: &Store) -> Result<Logs, Cause> {
    let read = store.read(|conn| {
        let sql = "SELECT thread_id, deleted_at IS NOT NULL,
              CASE WHEN deleted_at IS NOT NULL AND json_valid(payload_json)
                THEN json_extract(payload_json, '$.lineage.parentThreadId') END
            FROM orchestration_v2_projection_threads";
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([], |row| {
            let owner = Owner {
                thread: row.get(0)?,
                // One that is no text, of a damaged row, is no thread.
                parent: row.get(2).unwrap_or(None),
            };
            Ok((row.get::<_, bool>(1)?, owner))
        })?;
        Ok::<_, talia_store::Error>(rows.collect::<Result<Vec<_>, _>>()?)
    });
    let rows = read.await.map_err(cause)?;
    let name = |owner: &Owner| thread_log_path(Path::new(PROVIDER_LOG), &owner.thread);
    let live: BTreeSet<PathBuf> = rows
        .iter()
        .filter(|(deleted, _)| !deleted)
        .map(|(_, owner)| name(owner))
        .collect();
    let mut logs = Logs::new();
    for (deleted, owner) in rows {
        let name = name(&owner);
        if deleted && name != Path::new(NO_THREAD) && !live.contains(&name) {
            logs.entry(name).or_default().push(owner);
        }
    }
    Ok(logs)
}

/// The threads of these logs, each after the one that made it, which is the
/// order in which a command takes two locks.
fn parents_first<'a>(owners: impl Iterator<Item = &'a Owner>) -> Vec<&'a str> {
    let mut pending: BTreeMap<&str, &Owner> =
        owners.map(|owner| (owner.thread.as_str(), owner)).collect();
    let mut ordered = Vec::new();
    while let Some(first) = pending.keys().next().copied() {
        let mut chain = Vec::new();
        let mut next = pending.remove(first);
        while let Some(owner) = next {
            chain.push(owner.thread.as_str());
            next = owner
                .parent
                .as_deref()
                .and_then(|parent| pending.remove(parent));
        }
        ordered.extend(chain.into_iter().rev());
    }
    ordered
}

/// Those of `names` that still are the logs of deleted threads once their
/// threads' locks are held, which an import that brings a thread back takes
/// too. The locks are to be kept until the files are gone.
pub(crate) async fn still_deleted(
    store: &Store,
    dispatcher: &Arc<dyn Dispatcher>,
    before: &Logs,
    names: Vec<PathBuf>,
) -> Result<(Vec<ThreadGuard>, Vec<PathBuf>), Cause> {
    let owners = names.iter().filter_map(|name| before.get(name)).flatten();
    let mut guards = Vec::new();
    let mut locked = BTreeSet::new();
    for thread in parents_first(owners) {
        // A thread without a proper id cannot be locked, and keeps its log.
        if let Ok(id) = ThreadId::try_from(thread.to_owned()) {
            guards.push(dispatcher.lock_thread(&id).await);
            locked.insert(thread.to_owned());
        }
    }
    let now = of_deleted(store).await?;
    // One that another thread has come to share waits for the next time.
    let names = names
        .into_iter()
        .filter(|name| {
            now.get(name)
                .is_some_and(|owners| owners.iter().all(|it| locked.contains(&it.thread)))
        })
        .collect();
    Ok((guards, names))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parent_is_locked_before_what_it_made() {
        let owner = |thread: &str, parent: Option<&str>| Owner {
            thread: thread.to_owned(),
            parent: parent.map(str::to_owned),
        };
        let owners = [
            owner("a-child", Some("parent")),
            owner("b-grandchild", Some("a-child")),
            owner("parent", None),
            owner("z-alone", Some("elsewhere")),
        ];
        assert_eq!(
            parents_first(owners.iter()),
            ["parent", "a-child", "b-grandchild", "z-alone"]
        );
    }
}
