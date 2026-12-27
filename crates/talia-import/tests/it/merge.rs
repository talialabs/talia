//! An import into a talia in use: what comes is as in an import into an empty
//! one, and what was there stays as it was. The other homes are those that
//! released versions of T3 Code made (`versions`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use talia_app::{Need, ServerOptions, Want};
use talia_import::{Error, Merged, Merger, Parts, Progress};
use talia_kernel::{
    Cause, EventSink, KeysTaken, KeysToTake, OF_AN_OLD_IMPORT, SettingsTaken, SettingsWriter,
    StoredSettings, cause,
};
use talia_log::Log;
use talia_store::rusqlite::{Connection, types::ValueRef};
use talia_store::{Options, StateDir, Store};

use crate::home::{Home, changed, contents, env};
use crate::versions::{convert, projects, threads, unpacked, versions};

/// The tables of threads and what belongs to them, which an import brings whole.
const OF_THREADS: &[&str] = &[
    "orchestration_v2_projection_threads",
    "orchestration_v2_projection_runs",
    "orchestration_v2_projection_run_attempts",
    "orchestration_v2_projection_nodes",
    "orchestration_v2_projection_subagents",
    "orchestration_v2_projection_provider_threads",
    "orchestration_v2_projection_provider_turns",
    "orchestration_v2_projection_provider_sessions",
    "orchestration_v2_projection_provider_session_bindings",
    "orchestration_v2_projection_runtime_requests",
    "orchestration_v2_projection_messages",
    "orchestration_v2_projection_plans",
    "orchestration_v2_projection_turn_items",
    "orchestration_v2_turn_item_positions",
    "orchestration_v2_projection_checkpoint_scopes",
    "orchestration_v2_projection_checkpoints",
    "orchestration_v2_projection_context_handoffs",
    "orchestration_v2_projection_context_transfers",
    "orchestration_v2_projection_thread_item_counts",
    "orchestration_v2_projection_turn_item_counts",
    "orchestration_v2_projection_turn_item_ordinal_buckets",
];
const OTHERS: &[&str] = &["projection_projects", "scheduled_tasks", "home_widgets"];

/// The rows of a table as text, each with its columns by name. JSON is read, so
/// that the order of its fields does not count.
fn rows(db: &Connection, table: &str) -> Vec<String> {
    let mut statement = db.prepare(&format!("SELECT * FROM {table}")).unwrap();
    let names: Vec<String> = { statement.column_names() }.map(str::to_owned).collect();
    let read = statement.query_map([], |row| {
        let mut fields = BTreeMap::new();
        for (at, name) in names.iter().enumerate() {
            let value = match row.get_ref(at)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(number) => number.into(),
                ValueRef::Real(number) => number.into(),
                ValueRef::Text(text) | ValueRef::Blob(text) => {
                    let text = String::from_utf8_lossy(text);
                    match name.ends_with("_json") {
                        true => sorted(serde_json::from_str(&text).unwrap()),
                        false => text.into(),
                    }
                }
            };
            fields.insert(name.clone(), value);
        }
        Ok(json!(fields).to_string())
    });
    let mut rows: Vec<String> = read.unwrap().map(Result::unwrap).collect();
    rows.sort();
    rows
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            let fields: BTreeMap<String, Value> = { fields.into_iter() }
                .map(|(name, value)| (name, sorted(value)))
                .collect();
            json!(fields)
        }
        Value::Array(all) => all.into_iter().map(sorted).collect(),
        other => other,
    }
}

/// Every table that an import brings something to, and what the search finds.
pub fn all(db: &Connection) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = { OF_THREADS.iter().chain(OTHERS) }
        .map(|table| ((*table).to_owned(), rows(db, table)))
        .collect();
    let mut search = db
        .prepare(
            "SELECT message.message_id FROM orchestration_v2_message_search AS search
             JOIN orchestration_v2_projection_messages AS message ON message.rowid = search.rowid
             WHERE orchestration_v2_message_search MATCH 'tax OR mine' ORDER BY 1",
        )
        .unwrap();
    let ids = search.query_map([], |row| row.get(0)).unwrap();
    found.insert("search".to_owned(), ids.map(Result::unwrap).collect());
    found
}

/// A talia in use, in the folder `to` of a home, with a project and a thread of
/// its own.
pub struct Talia {
    home: PathBuf,
    pub store: Store,
    pub merger: Arc<Merger>,
}

const OWN: &str = "
INSERT INTO projection_projects
  (project_id, title, workspace_root, scripts_json, created_at, updated_at)
VALUES ('own', 'Own', '/nowhere/own', '[]', '2026-12-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z');
INSERT INTO orchestration_v2_projection_threads
  (thread_id, project_id, title, default_provider, runtime_mode, interaction_mode, created_at,
   updated_at, payload_json)
VALUES ('own-thread', 'own', 'Mine', 'claudeAgent', 'full-access', 'default',
  '2026-12-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z',
  json_object('id', 'own-thread', 'projectId', 'own', 'title', 'Mine'));
INSERT INTO orchestration_v2_projection_messages
  (message_id, thread_id, role, streaming, created_at, updated_at, payload_json, search_text)
VALUES ('own-message', 'own-thread', 'user', 0, '2026-12-01T00:00:00.000Z',
  '2026-12-01T00:00:00.000Z', json_object('id', 'own-message', 'text', 'all of this is mine'),
  'all of this is mine');";

impl Talia {
    pub async fn on(home: PathBuf) -> Self {
        Self::with(home, Want::absent()).await
    }

    async fn with(home: PathBuf, settings: Want<dyn SettingsWriter>) -> Self {
        let state = home.join("userdata");
        std::fs::create_dir_all(&state).unwrap();
        let store = Store::open(Options::new(StateDir::new(&state))).await;
        let store = store.unwrap();
        let env = Arc::new(env());
        if [DIE_IN, "TALIA_SPACE_TO"].map(std::env::var_os) != [None, None] {
            // Another process has other ids.
            for _ in 0..10_000 {
                let _ = env.uuids.v4();
            }
        }
        let sink: Arc<dyn EventSink> = Arc::new(Log::new(store.clone(), (*env).clone()));
        let options = ServerOptions {
            host: None,
            port: 0,
            base_dir: home.clone(),
            state_dir: state,
            cwd: home.clone(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        };
        let merger = Merger::new(Parts {
            options: Need::ready(Arc::new(options)),
            store: Need::ready(Arc::new(store.clone())),
            env: Need::ready(env),
            sink: Need::ready(sink),
            settings,
            projects: Want::absent(),
            tasks: Want::absent(),
        });
        Self {
            home,
            store,
            merger: Arc::new(merger),
        }
    }

    pub async fn of(home: &Home) -> Self {
        let talia = Self::on(home.to()).await;
        talia.sql(OWN).await;
        talia
    }

    async fn sql(&self, sql: &'static str) {
        let done = self.store.write(move |tx| {
            tx.execute_batch(sql)?;
            Ok::<_, talia_store::Error>(())
        });
        done.await.unwrap();
    }

    pub fn db(&self) -> Connection {
        Connection::open(self.home.join("userdata/statev2.sqlite")).unwrap()
    }

    pub async fn merge(&self, home: &Home) -> Merged {
        self.hearing(home, Box::new(|_| {})).await
    }

    async fn hearing(&self, home: &Home, progress: Progress) -> Merged {
        self.merger.merge(home.from(), progress).await.unwrap()
    }

    /// The one number that `sql` asks for.
    fn count(&self, sql: &str) -> i64 {
        self.db().query_row(sql, [], |row| row.get(0)).unwrap()
    }

    /// Nothing of the work is left beside or in the state folder.
    pub fn assert_tidy(&self) {
        let beside = std::fs::read_dir(&self.home).unwrap().flatten();
        let names: Vec<String> = beside
            .map(|entry| entry.file_name().into_string().unwrap())
            .filter(|name| name.contains("merging"))
            .collect();
        assert_eq!(names, [] as [&str; 0]);
        assert!(!self.home.join("userdata/importing.json").exists());
    }
}

/// `whole` with the rows of `more`, and nothing else.
pub fn assert_sum(
    found: &BTreeMap<String, Vec<String>>,
    parts: [&BTreeMap<String, Vec<String>>; 2],
    what: &str,
) {
    for (table, found) in found {
        let mut both: Vec<&String> = parts.iter().flat_map(|part| &part[table]).collect();
        both.sort();
        let found: Vec<&String> = found.iter().collect();
        assert_eq!(found, both, "{what}: {table}");
    }
}

/// What an import of `home` into an empty folder makes.
pub async fn plain(version: &str, is_old: bool) -> BTreeMap<String, Vec<String>> {
    let home = unpacked(version);
    home.import().await.unwrap();
    if is_old {
        convert(&home).await;
    }
    let mut made = all(&home.imported());
    for row in made.get_mut(OF_THREADS[0]).unwrap() {
        *row = announced(row);
    }
    made
}

/// The row of a thread once an event told of it, as each does that it gets
/// here: the column has the time that the thread has, and a field that talia
/// does not know is gone. That one says nothing: it is empty.
fn announced(row: &str) -> String {
    let mut row: Value = serde_json::from_str(row).unwrap();
    let thread = row["payload_json"].as_object_mut().unwrap();
    if let Some(result) = thread.remove("lastResultAt") {
        assert_eq!(result, Value::Null);
    }
    let at = row["payload_json"]["updatedAt"].clone();
    // The other way round the thread would lose when it moved last.
    assert!(row["updated_at"].as_str() <= at.as_str(), "{row}");
    row["updated_at"] = at;
    sorted(row).to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_release_goes_into_a_talia_in_use() {
    for made in &versions() {
        let version = made["version"].as_str().unwrap();
        let home = unpacked(version);
        let talia = Talia::of(&home).await;
        let (own, there) = (all(&talia.db()), contents(&home.from()));

        let looked = talia.merger.look(&home.from()).await.unwrap();
        assert_eq!(
            all(&talia.db()),
            own,
            "{version}: looking changed something"
        );
        let made_threads = made["threads"].as_array().unwrap().len();
        assert_eq!(looked.threads_new, made_threads, "{version}");
        assert_eq!(looked.refused, None, "{version}");

        let merged = talia.merge(&home).await;
        let after = contents(&home.from());
        assert!(changed(&there, &after).is_empty(), "{version}: the source");
        assert_eq!(merged.threads, made_threads, "{version}");
        assert_eq!(merged.left_out, [], "{version}");
        assert!(merged.is_complete(), "{version}: {merged}");
        assert_eq!(merged.there.messages, looked.messages, "{version}");
        talia.assert_tidy();

        let db = talia.db();
        assert_eq!(all(&connect(&merged.backup)), own, "{version}: the backup");
        let expected = plain(version, made["generation"] == 1).await;
        let found = all(&db);
        assert_sum(&found, [&own, &expected], version);

        // What the release said itself, in the words of the other test.
        let without_own = |all: Value| -> Vec<Value> {
            let all = all.as_array().unwrap().iter().cloned();
            { all.filter(|one| !one["id"].as_str().unwrap().starts_with("own")) }.collect()
        };
        assert_eq!(
            json!(without_own(projects(&db))),
            made["projects"],
            "{version}"
        );
        assert_eq!(
            json!(without_own(threads(&db))),
            made["threads"],
            "{version}"
        );

        // Once more: all of it is here.
        let again = talia.merge(&home).await;
        assert_eq!(
            (again.threads, again.threads_here),
            (0, made_threads),
            "{version}"
        );
        assert_eq!(
            (again.attachments, again.schedules.len()),
            (0, 0),
            "{version}"
        );
        assert_eq!(all(&talia.db()), found, "{version}: a second import");
        let looked = talia.merger.look(&home.from()).await.unwrap();
        assert_eq!(looked.threads_new, 0, "{version}");
        talia.store.close().await;
    }
}

fn connect(database: &Path) -> Connection {
    Connection::open(database).unwrap()
}

/// The home that the tests from here on change by hand.
const NEWEST: &str = "0.1.17";

/// A project here on the same folder takes the threads, under its own id.
#[tokio::test(flavor = "multi_thread")]
async fn projects_of_one_folder_are_joined() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    let folder: String = { home.database() }
        .query_row(
            "SELECT workspace_root FROM projection_projects WHERE project_id = 'made-shop'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let set = "UPDATE projection_projects SET workspace_root = ?1 WHERE project_id = 'own'";
    talia.db().execute(set, [folder]).unwrap();
    home.database()
        .execute_batch(
            "UPDATE projection_projects SET project_icon_json = '\"theirs\"',
                    tracked_folders_json = '[{\"path\": \"/more\", \"name\": \"more\"}]'
             WHERE project_id = 'made-shop'",
        )
        .unwrap();

    let looked = talia.merger.look(&home.from()).await.unwrap();
    let becomes: Vec<(&str, &str)> = { looked.projects.iter() }
        .map(|project| (project.title.as_str(), project.becomes))
        .collect();
    assert_eq!(becomes, [("Notes", "new"), ("Shop", "joins")]);
    let merged = talia.merge(&home).await;
    assert_eq!(
        (merged.projects, merged.joined_projects),
        (vec!["Notes".to_owned()], vec!["Shop".to_owned()])
    );
    let db = talia.db();
    let count = |sql: &str| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    let of_shop = "SELECT count(*) FROM orchestration_v2_projection_threads
         WHERE project_id = 'made-shop' OR payload_json ->> '$.projectId' = 'made-shop'";
    assert_eq!(count(of_shop), 0);
    assert!(
        count("SELECT count(*) FROM orchestration_v2_projection_threads WHERE project_id = 'own'")
            > 1
    );
    assert_eq!(
        count("SELECT count(*) FROM scheduled_tasks WHERE project_id = 'made-shop'"),
        0
    );
    let (title, icon, folders): (String, String, String) = db
        .query_row(
            "SELECT title, project_icon_json, tracked_folders_json FROM projection_projects
             WHERE project_id = 'own'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!((title.as_str(), icon.as_str()), ("Own", "\"theirs\""));
    assert!(folders.contains("/more"), "{folders}");

    // Once joined, what a person does to the project here stays.
    talia
        .sql("UPDATE projection_projects SET tracked_folders_json = '[]' WHERE project_id = 'own'")
        .await;
    talia.merge(&home).await;
    let folders: String = { talia.db() }
        .query_row(
            "SELECT tracked_folders_json FROM projection_projects WHERE project_id = 'own'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(folders, "[]");
}

/// After an import somebody works on here, and there too.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_done_here_since_stays() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    talia.merge(&home).await;
    talia
        .sql(
            "UPDATE orchestration_v2_projection_threads SET deleted_at = '2026-12-24T00:00:00.000Z',
                    title = 'Deleted thread'
             WHERE thread_id = 'made-pinned';
             UPDATE orchestration_v2_projection_threads SET title = 'My own name'
             WHERE thread_id = 'made-long';",
        )
        .await;
    home.database()
        .execute_batch(
            "INSERT INTO orchestration_v2_projection_messages
               (message_id, thread_id, role, streaming, created_at, updated_at, payload_json)
             SELECT 'later', thread_id, role, streaming, '2027-01-01T00:00:00.000Z', updated_at,
                    json_set(payload_json, '$.id', 'later')
             FROM orchestration_v2_projection_messages WHERE thread_id = 'made-settled' LIMIT 1;
             INSERT INTO orchestration_v2_projection_threads
             SELECT 'made-new', project_id, 'New there', default_provider, runtime_mode,
                    interaction_mode, NULL, created_at, updated_at, NULL, NULL,
                    json_set(payload_json, '$.id', 'made-new', '$.title', 'New there',
                             '$.activeProviderThreadId', NULL),
                    provider_instance_id, NULL
             FROM orchestration_v2_projection_threads WHERE thread_id = 'made-settled';",
        )
        .unwrap();
    let before = all(&talia.db());

    let merged = talia.merge(&home).await;
    assert_eq!(merged.threads, 1);
    assert_eq!(merged.went_on, ["Done with"]);
    let why: Vec<&str> = merged.left_out.iter().map(|one| one.why.as_str()).collect();
    assert_eq!(why, ["it was deleted here"]);
    let after = all(&talia.db());
    for table in OF_THREADS.iter().chain(OTHERS) {
        let (before, after) = (&before[*table], &after[*table]);
        let gone: Vec<&String> = before.iter().filter(|row| !after.contains(row)).collect();
        assert_eq!(gone, [] as [&String; 0], "{table} lost or changed a row");
        let new: Vec<&String> = after.iter().filter(|row| !before.contains(row)).collect();
        assert!(
            new.iter().all(|row| row.contains("made-new")),
            "{table}: {new:?}"
        );
    }
}

/// A thread that does not read would take the list of all threads along.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_cannot_be_read_stays_out() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    home.database()
        .execute_batch(
            "UPDATE orchestration_v2_projection_messages SET payload_json = '{\"id\": 1}'
             WHERE thread_id = 'made-long'",
        )
        .unwrap();
    let merged = talia.merge(&home).await;
    let left: Vec<(&str, &str)> = { merged.left_out.iter() }
        .map(|one| (one.title.as_str(), one.why.as_str()))
        .collect();
    let why = "one of its messages cannot be read. The other app still has it";
    assert_eq!(left, [("Prices with tax", why)]);
    for table in OF_THREADS {
        let rows = rows(&talia.db(), table);
        assert!(!rows.iter().any(|row| row.contains("made-long")), "{table}");
    }
}

/// Why each thread that did not come did not, by its title.
fn reasons(merged: &Merged) -> Vec<(&str, &str)> {
    { merged.left_out.iter() }
        .map(|one| (one.title.as_str(), one.why.as_str()))
        .collect()
}

/// `thread` goes on from the first turn of `source`.
fn forks(thread: &str, source: &str) -> String {
    format!(
        "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_set(payload_json, '$.forkedFrom', json_object(
               'type', 'run', 'threadId', '{source}', 'runId', 'run:thread:{source}:ordinal:1'))
         WHERE thread_id = '{thread}';"
    )
}

/// A fork shows what was said before it from the rows of the other thread,
/// which the other app keeps for that when somebody deletes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_fork_comes_with_what_it_goes_on_from() {
    let deleted = "deleted_at = '2026-12-24T23:00:00.000Z'";
    let set_deleted = |id: &str| {
        format!(
            "UPDATE orchestration_v2_projection_threads SET {deleted},
               payload_json = json_set(payload_json, '$.deletedAt', '2026-12-24T23:00:00.000Z')
             WHERE thread_id = '{id}';"
        )
    };
    let home = unpacked(NEWEST);
    let sql = [
        forks("made-tree", "made-settled"),
        forks("made-settled", "made-archived"),
        set_deleted("made-settled"),
        set_deleted("made-archived"),
        set_deleted("made-snoozed"),
    ];
    home.database().execute_batch(&sql.concat()).unwrap();
    let talia = Talia::of(&home).await;
    let merged = talia.merge(&home).await;
    assert_eq!((merged.threads, reasons(&merged)), (4, vec![]));
    assert!(merged.is_complete(), "{merged}");
    assert_eq!((merged.there.threads, merged.there.messages), (4, 19));
    let hidden = "SELECT count(*) FROM orchestration_v2_projection_messages
         JOIN orchestration_v2_projection_threads AS thread USING (thread_id)
         WHERE thread.deleted_at IS NOT NULL";
    assert_eq!(talia.count(hidden), 4);
    let snoozed = "SELECT count(*) FROM orchestration_v2_projection_threads
         WHERE thread_id = 'made-snoozed'";
    assert_eq!(talia.count(snoozed), 0);
    // Both servers keep snapshots under the ids of what they share.
    let note = std::fs::read_to_string(talia.home.join("userdata/imported.json")).unwrap();
    assert!(
        note.contains("made-settled") && note.contains("made-archived"),
        "{note}"
    );
    let again = talia.merge(&home).await;
    assert_eq!((again.threads, reasons(&again)), (0, vec![]));

    // One of a turn that came later there, which does not come here.
    home.database()
        .execute_batch(
            "INSERT INTO orchestration_v2_projection_threads
             SELECT 'made-new', project_id, 'New there', default_provider, runtime_mode,
                    interaction_mode, NULL, created_at, updated_at, NULL, NULL,
                    json_set(payload_json, '$.id', 'made-new', '$.activeProviderThreadId', NULL,
                             '$.forkedFrom', json_object('type', 'run', 'threadId', 'made-long',
                                                         'runId', 'later')),
                    provider_instance_id, NULL
             FROM orchestration_v2_projection_threads WHERE thread_id = 'made-tree'",
        )
        .unwrap();
    let again = talia.merge(&home).await;
    let why = "it goes on from a turn that the thread here does not have";
    assert_eq!(reasons(&again), [("New there", why)]);

    // A side chat does not show what was said before it. And what is here stays
    // when nobody can read it there any more.
    home.database()
        .execute_batch(
            "INSERT INTO orchestration_v2_projection_threads
             SELECT 'made-newer', project_id, 'Newer there', default_provider, runtime_mode,
                    interaction_mode, NULL, created_at, updated_at, NULL, NULL,
                    json_set(payload_json, '$.id', 'made-newer', '$.forkedFrom.threadId',
                             'made-pinned', '$.forkedFrom.runId', 'run:thread:made-pinned:ordinal:1'),
                    provider_instance_id, NULL
             FROM orchestration_v2_projection_threads WHERE thread_id = 'made-new';
             UPDATE orchestration_v2_projection_threads
             SET payload_json = json_set(payload_json, '$.lineage.sideChat', json('true'))
             WHERE thread_id = 'made-new';
             UPDATE orchestration_v2_projection_threads SET payload_json = '{\"id\": 1}'
             WHERE thread_id = 'made-pinned';",
        )
        .unwrap();
    let last = talia.merge(&home).await;
    assert_eq!((last.threads, reasons(&last)), (2, vec![]));
    assert_eq!(last.threads_here, again.threads_here);
}

/// Without what it goes on from, a fork would begin in the middle.
#[tokio::test(flavor = "multi_thread")]
async fn a_fork_stays_with_what_does_not_come() {
    let home = unpacked(NEWEST);
    let sql = [
        forks("made-tree", "made-long"),
        forks("made-busy", "made-tree"),
        forks("made-snoozed", "made-pinned"),
        forks("made-archived", "made-settled"),
        "UPDATE orchestration_v2_projection_messages SET payload_json = '{\"id\": 1}'
         WHERE thread_id = 'made-long';
         UPDATE orchestration_v2_projection_threads SET payload_json = '{\"id\": 1}'
         WHERE thread_id = 'made-settled';"
            .to_owned(),
    ];
    home.database().execute_batch(&sql.concat()).unwrap();
    let talia = Talia::of(&home).await;
    talia
        .sql(
            "INSERT INTO orchestration_v2_projection_threads
             SELECT 'made-pinned', project_id, 'Pinned', default_provider, runtime_mode,
                    interaction_mode, NULL, created_at, updated_at, NULL, '2026-12-24T23:00:00.000Z',
                    json_set(payload_json, '$.id', 'made-pinned'), provider_instance_id, NULL
             FROM orchestration_v2_projection_threads WHERE thread_id = 'own-thread'",
        )
        .await;
    let merged = talia.merge(&home).await;
    let gone = "it goes on from a thread that did not come";
    let mut why = reasons(&merged);
    why.sort_unstable();
    // The list of threads cannot show this one, so the copy leaves it out.
    let settled = why.remove(0);
    assert!(
        settled.0 == "Done with" && settled.1.contains("cannot be read"),
        "{settled:?}"
    );
    let left = "SELECT count(*) FROM orchestration_v2_projection_threads
         WHERE thread_id = 'made-settled'";
    assert_eq!(talia.count(left), 0);
    assert_eq!(
        why,
        [
            ("Pinned", "it was deleted here"),
            (
                "Prices with tax",
                "one of its messages cannot be read. The other app still has it"
            ),
            ("Put away", gone),
            ("Still at work", gone),
            ("Stock in a worktree", gone),
            (
                "Until spring",
                "it goes on from a thread that was deleted here"
            ),
        ]
    );
}

/// An old thread is converted whole, or stays where it is.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_thread_with_a_broken_message_stays_out() {
    let home = unpacked("0.0.45");
    home.first_database()
        .execute_batch(
            "UPDATE projection_thread_messages SET text = x'ff'
             WHERE message_id = 'made-message-1'",
        )
        .unwrap();
    let talia = Talia::of(&home).await;
    let merged = talia.merge(&home).await;
    let why = "its old transcript cannot be read. The other app still has it";
    assert_eq!(reasons(&merged), [("Prices with tax", why)]);
    assert!(merged.is_complete(), "{merged}");
    for table in OF_THREADS {
        let rows = rows(&talia.db(), table);
        assert!(!rows.iter().any(|row| row.contains("made-long")), "{table}");
    }
}

/// Both apps ran the same workflow for the same reason, and the runs of the
/// other one are not those of this one.
#[tokio::test(flavor = "multi_thread")]
async fn a_workflow_run_comes_whole_or_not_at_all() {
    const RUN: &str = "INSERT INTO workflow_runs
        (run_id, workflow, version, engine_tag, idempotency_key, title, status, started_at,
         updated_at, ended_at) VALUES";
    const REST: &str = "'Daily', 'completed', '2026-12-01T00:00:00.000Z',
        '2026-12-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z');";
    let home = unpacked(NEWEST);
    let there = format!(
        "{RUN} ('new', 'daily', 1, 'v', 'monday', {REST}
         {RUN} ('twice', 'daily', 1, 'v', 'tuesday', {REST}
         {RUN} ('same', 'daily', 1, 'v', 'friday', {REST}
         INSERT INTO workflow_run_result_previews VALUES ('new', '1'), ('twice', '1');
         INSERT INTO workflow_steps (run_id, name, kind, status, started_at)
         VALUES ('new', 'a', 'step', 'completed', 'x'), ('twice', 'a', 'step', 'completed', 'x'),
                ('same', 'theirs', 'step', 'completed', 'x');"
    );
    home.database().execute_batch(&there).unwrap();
    let talia = Talia::of(&home).await;
    let here = format!(
        "{RUN} ('mine', 'daily', 2, 'v', 'tuesday', {REST}
         {RUN} ('same', 'daily', 1, 'v', 'friday', {REST}"
    );
    talia.db().execute_batch(&here).unwrap();
    let merged = talia.merge(&home).await;
    assert_eq!(merged.threads, 7);
    let texts = |sql: &str| -> Vec<String> {
        let db = talia.db();
        let mut statement = db.prepare(sql).unwrap();
        let found = statement.query_map([], |row| row.get(0)).unwrap();
        found.map(Result::unwrap).collect()
    };
    let runs = "SELECT run_id FROM workflow_runs ORDER BY 1";
    assert_eq!(texts(runs), ["mine", "new", "same"]);
    let steps = "SELECT DISTINCT run_id FROM workflow_steps ORDER BY 1";
    assert_eq!(texts(steps), ["new"]);
    assert_eq!(
        texts("SELECT run_id FROM workflow_run_result_previews"),
        ["new"]
    );
    talia
        .sql("DELETE FROM workflow_runs WHERE run_id = 'new'")
        .await;
    talia.merge(&home).await;
    assert_eq!(texts(runs), ["mine", "same"]);
}

/// What somebody says in a thread that just came, or deletes, is not missing.
#[tokio::test(flavor = "multi_thread")]
async fn somebody_goes_on_while_it_still_runs() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    let state = talia.home.clone();
    let progress = move |step: &str| {
        if step == "Bringing schedules and settings" {
            let db = connect(&state.join("userdata/statev2.sqlite"));
            db.execute_batch(
                "INSERT INTO orchestration_v2_projection_messages
                   (message_id, thread_id, role, streaming, created_at, updated_at, payload_json)
                 SELECT 'new-here', thread_id, role, streaming, created_at, updated_at,
                        json_set(payload_json, '$.id', 'new-here')
                 FROM orchestration_v2_projection_messages WHERE thread_id = 'made-long' LIMIT 1;
                 UPDATE orchestration_v2_projection_threads
                 SET deleted_at = '2026-12-24T23:00:00.000Z' WHERE thread_id = 'made-pinned';
                 DELETE FROM orchestration_v2_projection_messages WHERE thread_id = 'made-pinned'",
            )
            .unwrap();
        }
    };
    let merged = talia.hearing(&home, Box::new(progress)).await;
    assert_eq!(talia.count("SELECT count(*) FROM orchestration_v2_projection_messages WHERE message_id = 'new-here'"), 1);
    assert!(merged.is_complete(), "{merged}");
}

/// A scheduled task and a project that somebody removed here since.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_removed_here_since_stays_away() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    let looked = talia.merger.look(&home.from()).await.unwrap();
    assert_eq!(looked.schedules, ["Every morning"]);
    assert_eq!(talia.merge(&home).await.schedules, ["Every morning"]);
    talia
        .sql(
            "DELETE FROM scheduled_tasks;
             UPDATE projection_projects SET deleted_at = '2026-12-24T23:00:00.000Z'
             WHERE project_id = 'made-notes';",
        )
        .await;
    home.database()
        .execute_batch(
            "INSERT INTO orchestration_v2_projection_threads
             SELECT 'made-new', project_id, 'New there', default_provider, runtime_mode,
                    interaction_mode, NULL, created_at, updated_at, NULL, NULL,
                    json_set(payload_json, '$.id', 'made-new', '$.activeProviderThreadId', NULL),
                    provider_instance_id, NULL
             FROM orchestration_v2_projection_threads WHERE thread_id = 'made-archived';
             INSERT INTO scheduled_tasks SELECT 'second', title || ' again', prompt, enabled,
                    schedule_json, project_id, thread_id, workspace_strategy_json,
                    model_selection_json, runtime_mode, interaction_mode, created_by,
                    creation_source, created_at, updated_at, next_run_at, last_run_at,
                    last_run_status, last_run_error, run_count, NULL, NULL,
                    last_run_webhook_delivery_id, thread_mode, pending_outcome_thread_id,
                    pending_outcome_message_id, gate_script, send_mode, last_run_queued
             FROM scheduled_tasks;",
        )
        .unwrap();
    let looked = talia.merger.look(&home.from()).await.unwrap();
    assert_eq!(looked.schedules, ["Every morning again"]);
    assert_eq!((looked.threads_new, looked.threads_without_project), (0, 1));
    let merged = talia.merge(&home).await;
    assert_eq!(merged.schedules, ["Every morning again"]);
    assert_eq!(
        reasons(&merged),
        [("New there", "its project was deleted here")]
    );
    assert_eq!(talia.count("SELECT count(*) FROM scheduled_tasks"), 1);

    // The imports of before December 25, 2026 did not note what they brought.
    talia.sql("DELETE FROM scheduled_tasks").await;
    let path = talia.home.join("userdata/imported.json");
    let mut note: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    note.as_object_mut().unwrap().remove("came").unwrap();
    note["importedAt"] = json!("2030-01-01T00:00:00.000Z");
    std::fs::write(&path, note.to_string()).unwrap();
    home.database()
        .execute_batch(
            "UPDATE scheduled_tasks SET title = 'Later', created_at = '2030-01-01T00:00:00.001Z'
             WHERE task_id = 'second'",
        )
        .unwrap();
    let looked = talia.merger.look(&home.from()).await.unwrap();
    assert_eq!(looked.schedules, ["Later"]);
    assert_eq!(talia.merge(&home).await.schedules, ["Later"]);
    let looked = talia.merger.look(&home.from()).await.unwrap();
    assert_eq!(looked.schedules, [""; 0]);
}

/// Both apps list the same session of an agent under the same id, and each goes
/// on with it by itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_both_had_is_nobodys_copy() {
    const SAID: &str = "UPDATE orchestration_v2_projection_messages
         SET created_at = '2026-12-01T00:00:00.000Z' WHERE thread_id = 'made-settled';";
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    talia.merge(&home).await;
    talia.sql(SAID).await;
    // As if no import had brought them.
    std::fs::remove_file(talia.home.join("userdata/imported.json")).unwrap();
    let later = "INSERT INTO orchestration_v2_projection_messages
           (message_id, thread_id, role, streaming, created_at, updated_at, payload_json)
         SELECT 'later', thread_id, role, streaming, '2026-12-02T00:00:00.000Z', updated_at,
                json_set(payload_json, '$.id', 'later')
         FROM orchestration_v2_projection_messages WHERE thread_id = 'made-settled' LIMIT 1;
         UPDATE orchestration_v2_projection_threads
         SET thread_id = 'made-new', payload_json = json_set(payload_json, '$.id', 'made-new')
         WHERE thread_id = 'made-archived';";
    let there = home.database();
    there.execute_batch(&[SAID, later].concat()).unwrap();
    let before = all(&talia.db());
    let merged = talia.merge(&home).await;
    assert_eq!((merged.threads, merged.threads_here), (1, 6));
    assert_eq!(merged.went_on, ["Done with"]);
    let after = all(&talia.db());
    for table in OF_THREADS {
        for row in &before[*table] {
            assert!(after[*table].contains(row), "{table} lost {row}");
        }
    }
    let note = std::fs::read(talia.home.join("userdata/imported.json")).unwrap();
    let note: Value = serde_json::from_slice(&note).unwrap();
    let threads = note["threads"].as_array().unwrap();
    assert_eq!(threads, &[json!("made-new")]);
}

/// A thread here that was made of the session `session`.
const MADE_OF_ONE: &str = "
INSERT INTO orchestration_v2_projection_threads
  (thread_id, project_id, title, default_provider, runtime_mode, interaction_mode,
   created_at, updated_at, payload_json)
VALUES ('import:claudeAgent:session', 'own', 'From its session', 'claudeAgent',
  'full-access', 'default', '2026-12-02T00:00:00.000Z', '2026-12-02T00:00:00.000Z',
  json_object('id', 'import:claudeAgent:session', 'projectId', 'own'));
INSERT INTO orchestration_v2_projection_provider_threads
  (provider_thread_id, thread_id, provider, status, updated_at, payload_json)
VALUES ('of-session', 'import:claudeAgent:session', 'claudeAgent', 'idle',
  '2026-12-02T00:00:00.000Z',
  json_object('id', 'of-session', 'nativeThreadRef', json_object('nativeId', 'session')));";

/// The thread `id` there goes on in that session.
fn of_session(id: &str) -> String {
    format!(
        "UPDATE orchestration_v2_projection_provider_threads
         SET payload_json = json_set(payload_json, '$.nativeThreadRef', json_object(
               'driver', 'claudeAgent', 'nativeId', 'session', 'strength', 'strong'))
         WHERE thread_id = '{id}';"
    )
}

/// A session of Claude Code that the first start made a thread of, and that the
/// other app has a thread of, too. The other way round the list of the sessions
/// has it as here already (`talia-server`, `tests/it/sessions.rs`).
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_is_here_does_not_come_twice() {
    let home = unpacked(NEWEST);
    home.database()
        .execute_batch(&of_session("made-archived"))
        .unwrap();
    let talia = Talia::of(&home).await;
    talia.sql(MADE_OF_ONE).await;
    let looked = talia.merger.look(&home.from()).await.unwrap();
    assert_eq!((looked.threads_new, looked.threads_here), (6, 1));
    let merged = talia.merge(&home).await;
    let left: Vec<(&str, &str)> = { merged.left_out.iter() }
        .map(|one| (one.title.as_str(), one.why.as_str()))
        .collect();
    let [("Put away", why)] = left[..] else {
        panic!("{left:?}");
    };
    assert!(why.starts_with("it is here already, as a thread made of the same session"));
    assert_eq!((merged.threads, merged.twice.len()), (6, 0));

    // Once that thread is deleted here, the other app's comes with the next import.
    let deleted = "UPDATE orchestration_v2_projection_threads
        SET deleted_at = '2026-12-03T00:00:00.000Z' WHERE thread_id = 'import:claudeAgent:session'";
    talia.sql(deleted).await;
    let merged = talia.merge(&home).await;
    assert_eq!((merged.threads, merged.left_out.len()), (1, 0));
}

/// Nothing stays there that is not here: a thread that says more comes, and so
/// does one that another needs.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_stays_there_only_when_all_of_it_is_here() {
    // The thread also goes on in, or its subagent has, another session.
    let another = |owner: &str, session: &str| {
        format!(
            "INSERT INTO orchestration_v2_projection_provider_threads
               (provider_thread_id, thread_id, owner_node_id, provider, driver,
                provider_instance_id, status, updated_at, payload_json)
             SELECT 'another', thread_id, {owner}, provider, driver, provider_instance_id, status,
               updated_at, json_set(payload_json, '$.id', 'another', '$.ownerNodeId', {owner},
                 '$.nativeThreadRef', {session})
             FROM orchestration_v2_projection_provider_threads WHERE thread_id = 'made-archived';"
        )
    };
    let not_here =
        "json_object('driver', 'claudeAgent', 'nativeId', 'not here', 'strength', 'strong')";
    let archived = of_session("made-archived");
    let both = [&*archived, &of_session("made-settled")].concat();
    // What it said in the old format is in no session.
    let old = "INSERT INTO orchestration_v2_legacy_imports
           (thread_id, source_updated_at, shell_imported_at, transcript_imported_at)
         VALUES ('made-archived', '2026-06-01T00:00:00.000Z', '2026-07-01T00:00:00.000Z',
           '2026-07-01T00:00:00.000Z');";
    let cases = [
        (another("NULL", not_here), 7, vec![]),
        // It did not begin, or waits.
        (another("NULL", "NULL"), 7, vec![]),
        (another("'node'", not_here), 6, vec!["Put away"]),
        (old.to_owned(), 7, vec![]),
        (forks("made-tree", "made-archived"), 7, vec![]),
        // Nobody needs the one that only another one needs that is here.
        (
            both.clone() + &forks("made-settled", "made-archived"),
            5,
            vec!["Done with", "Put away"],
        ),
        (
            both + &forks("made-settled", "made-archived") + &forks("made-tree", "made-settled"),
            7,
            vec![],
        ),
    ];
    for (at, (sql, came, stays)) in cases.into_iter().enumerate() {
        let home = unpacked(NEWEST);
        home.database()
            .execute_batch(&[&*archived, &sql].concat())
            .unwrap();
        let talia = Talia::of(&home).await;
        talia.sql(MADE_OF_ONE).await;
        let looked = talia.merger.look(&home.from()).await.unwrap();
        let expected = (came, stays.len());
        assert_eq!(
            (looked.threads_new, looked.threads_here),
            expected,
            "case {at}"
        );
        let merged = talia.merge(&home).await;
        // Whatever is here twice then is named.
        assert_eq!(merged.twice.is_empty(), came < 7, "case {at}");
        let mut left: Vec<&str> = { merged.left_out.iter() }
            .map(|one| one.title.as_str())
            .collect();
        left.sort_unstable();
        assert_eq!((merged.threads, left), (came, stays), "case {at}");
    }
}

/// A thread of the old format always comes. The session that it had there is
/// only in the old table, also in the newer database.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_thread_that_is_here_as_its_session_is_named() {
    let old = unpacked("0.0.45");
    old.first_database()
        .execute_batch(
            "UPDATE provider_session_runtime
             SET resume_cursor_json = json_set(resume_cursor_json, '$.resume', 'session')
             WHERE thread_id = 'made-archived'",
        )
        .unwrap();

    // Converted there, where it never went on. And one that T3 Code made of a
    // session itself, which is here once.
    let converted = unpacked(NEWEST);
    converted
        .database()
        .execute_batch(
            "UPDATE orchestration_v2_projection_provider_threads
             SET payload_json = json_set(payload_json, '$.nativeThreadRef', NULL)
             WHERE thread_id = 'made-archived';
             INSERT INTO orchestration_v2_legacy_imports
               (thread_id, source_updated_at, shell_imported_at, transcript_imported_at)
             VALUES ('made-archived', '2026-06-01T00:00:00.000Z', '2026-07-01T00:00:00.000Z',
               '2026-07-01T00:00:00.000Z');
             INSERT INTO orchestration_v2_projection_threads
               (thread_id, project_id, title, default_provider, runtime_mode, interaction_mode,
                created_at, updated_at, payload_json)
             SELECT 'import:claudeAgent:other', project_id, 'Of another', default_provider,
               runtime_mode, interaction_mode, created_at, updated_at,
               json_set(replace(payload_json, 'made-settled', 'import:claudeAgent:other'),
                 '$.title', 'Of another', '$.activeProviderThreadId', 'of-other')
             FROM orchestration_v2_projection_threads WHERE thread_id = 'made-settled';
             INSERT INTO orchestration_v2_projection_provider_threads
               (provider_thread_id, thread_id, provider, status, updated_at, payload_json)
             SELECT 'of-other', 'import:claudeAgent:other', provider, status, updated_at,
               json_set(replace(payload_json, 'made-settled', 'import:claudeAgent:other'),
                 '$.id', 'of-other', '$.nativeThreadRef.nativeId', 'other')
             FROM orchestration_v2_projection_provider_threads WHERE thread_id = 'made-settled';
             INSERT INTO provider_session_runtime
               (thread_id, provider_name, adapter_key, status, last_seen_at, resume_cursor_json)
             VALUES
               ('made-archived', 'claudeAgent', 'claudeAgent', 'stopped',
                '2026-06-01T00:00:00.000Z', '{\"threadId\":\"made-archived\",\"resume\":\"session\"}'),
               ('import:claudeAgent:other', 'claudeAgent', 'claudeAgent', 'stopped',
                '2026-06-01T00:00:00.000Z', '{\"resume\":\"other\"}'),
               ('made-pinned', 'claudeAgent', 'claudeAgent', 'stopped',
                '2026-06-01T00:00:00.000Z', '{');",
        )
        .unwrap();

    for (home, came) in [(old, 7), (converted, 8)] {
        let talia = Talia::of(&home).await;
        talia.sql(MADE_OF_ONE).await;
        let merged = talia.merge(&home).await;
        assert_eq!(merged.threads, came);
        assert_eq!(merged.left_out, [], "{came}");
        assert_eq!(merged.twice, ["From its session"], "{came}");
    }
}

/// Which keys to take from where.
type Told = Option<(PathBuf, Vec<String>)>;

/// Settings that were told what came before, each time, and which keys to take,
/// and that took these.
#[derive(Default)]
struct Hearing(
    Mutex<Vec<BTreeSet<String>>>,
    Vec<&'static str>,
    Mutex<Vec<Told>>,
);

#[async_trait::async_trait]
impl SettingsWriter for Hearing {
    async fn update(&self, _: Value) -> Result<Arc<talia_contracts::ServerSettings>, Cause> {
        Err(cause("nobody changes them"))
    }

    async fn hold_pulls(&self, _: &[String]) -> Result<bool, Cause> {
        Ok(false)
    }

    async fn take_in(
        &self,
        _: &Path,
        _: &BTreeMap<String, String>,
        before: &BTreeSet<String>,
        keys: Option<KeysToTake<'_>>,
    ) -> Result<SettingsTaken, Cause> {
        self.0.lock().unwrap().push(before.clone());
        let told = keys.map(|keys| (keys.state.to_owned(), keys.places.to_vec()));
        self.2.lock().unwrap().push(told);
        let saved = json!({"name": "WORK_KEY", "value": "", "sensitive": true,
            "valueRedacted": keys.is_some()});
        let one = |name: &str| vec![name.to_owned()];
        Ok(SettingsTaken {
            taken: self.1.iter().map(|name| (*name).to_owned()).collect(),
            kept: one("another here"),
            keybindings_kept: one("another key"),
            on_both: one("the same"),
            keys: keys.map(|_| KeysTaken {
                taken: one(WORK_KEY),
                apart: one("providerInstances.moved.config.apiKey"),
                ..KeysTaken::default()
            }),
            here: StoredSettings(
                json!({"providerInstances": {"claude_work": {"environment": [saved]}}}),
            ),
            ..SettingsTaken::default()
        })
    }

    fn api_keys(&self, settings: &Value, copy: &Value) -> Vec<String> {
        // The own settings of the other app, and what comes of them.
        assert!(settings.to_string().contains("valueRedacted"));
        assert!(!copy.to_string().contains("valueRedacted"));
        vec![WORK_KEY.to_owned()]
    }
}

/// Also what is another one here: once somebody removes that, the other app's
/// does not take its place.
#[tokio::test(flavor = "multi_thread")]
async fn every_setting_that_was_there_is_noted() {
    let home = unpacked(NEWEST);
    let settings = Arc::new(Hearing(Mutex::default(), vec!["came"], Mutex::default()));
    let talia = Talia::with(home.to(), Want::ready(settings.clone())).await;
    talia.sql(OWN).await;
    talia.merge(&home).await;
    talia.merge(&home).await;
    let noted = ["another here", "another key", "came", "the same"].map(str::to_owned);
    assert_eq!(
        *settings.0.lock().unwrap(),
        [BTreeSet::new(), BTreeSet::from(noted)]
    );

    // What an old import noted counts for the next one, and not again.
    let note = talia.home.join("userdata/imported.json");
    let old = std::fs::read_to_string(&note).unwrap();
    let old = old.replace(
        "\"the same\"",
        &format!("\"the same\", \"{OF_AN_OLD_IMPORT}\""),
    );
    std::fs::write(&note, old).unwrap();
    talia.merge(&home).await;
    talia.merge(&home).await;
    let heard = settings.0.lock().unwrap();
    let old = heard.iter().map(|before| before.contains(OF_AN_OLD_IMPORT));
    assert_eq!(old.collect::<Vec<_>>(), [false, false, true, false]);
}

/// Also a thread that was not converted yet, and one whose agent has no entry in
/// the settings.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_thread_with_an_agent_that_talia_does_not_have_is_named() {
    let home = unpacked("0.0.45");
    home.first_database()
        .execute_batch(
            "UPDATE projection_threads
             SET model_selection_json = json_set(model_selection_json, '$.instanceId', 'cursor')
             WHERE thread_id IN ('made-settled', 'made-long');
             -- This one does not come, so nobody can read it here.
             UPDATE projection_thread_messages SET text = x'ff' WHERE thread_id = 'made-long';",
        )
        .unwrap();
    let said = "This thread came and can be read, but talia cannot run Grok Build. To go on in it, \
                pick another agent:\n  Done with\n";
    let talia = Talia::with(home.path("used"), Want::absent()).await;
    talia.sql(OWN).await;
    let text = talia.merge(&home).await.to_string();
    assert!(text.contains(said), "{text}");
    let text = home.import().await.unwrap().to_string();
    assert!(text.contains(said), "{text}");
}

/// What only a newer database has is said in words, and not at all where nobody
/// ever saw it.
#[tokio::test(flavor = "multi_thread")]
async fn what_only_a_newer_database_has_is_said_in_words() {
    let home = unpacked("0.1.19-nightly.20261226.6833");
    home.database()
        .execute_batch(
            "UPDATE scheduled_tasks SET created_from_json = '{\"threadId\": \"made-long\"}';
             UPDATE orchestration_v2_effect_outbox SET deleted_thread_cleanup = 1;",
        )
        .unwrap();
    let talia = Talia::with(home.path("used"), Want::absent()).await;
    talia.sql(OWN).await;
    let merged = talia.merge(&home).await.to_string();
    let imported = home.import().await.unwrap().to_string();
    for text in [merged, imported] {
        assert!(
            text.contains("in which chat each scheduled task was made"),
            "{text}"
        );
        assert!(!text.contains("created_from_json"), "{text}");
        assert!(!text.contains("deleted_thread_cleanup"), "{text}");
    }
}

/// A setting and an agent that only the other app has are said in words, whether
/// this talia is in use or empty.
#[tokio::test(flavor = "multi_thread")]
async fn what_talia_does_not_have_is_named() {
    let home = unpacked(NEWEST);
    let path = home.from().join("userdata/settings.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut theirs: Value = serde_json::from_str(&text).unwrap();
    theirs["aNewerSetting"] = json!(true);
    // Nobody can use its key here, so nobody is asked for it.
    let token = json!({"name": "TOKEN", "value": "made-up", "sensitive": true});
    theirs["providerInstances"]["pilot"] = json!({
        "driver": "githubCopilot", "displayName": "Pilot at work", "environment": [token],
    });
    std::fs::write(&path, theirs.to_string()).unwrap();
    home.database()
        .execute_batch(
            "UPDATE orchestration_v2_projection_threads
             SET payload_json = json_set(payload_json, '$.modelSelection.instanceId', 'pilot')
             WHERE thread_id IN ('made-settled', 'made-pinned', 'made-snoozed');
             UPDATE orchestration_v2_projection_threads
             SET payload_json = json_set(payload_json, '$.lineage.parentThreadId', 'made-long',
                                         '$.lineage.relationshipToParent', 'fork')
             WHERE thread_id IN ('made-pinned', 'made-snoozed');
             UPDATE orchestration_v2_projection_threads
             SET payload_json = json_set(payload_json, '$.lineage.sideChat', json('true'))
             WHERE thread_id = 'made-snoozed';",
        )
        .unwrap();
    // A fork is in the list like any other, a side chat is not.
    let said = "These threads came and can be read, but talia cannot use their GitHub Copilot \
                account. To go on in one, pick another agent (GitHub Copilot can be added from the \
                ACP Registry, in Settings > Providers):\n  Done with\n  Pinned\n";

    let came = vec!["providerInstances.pilot", "threadGroupsEnabled"];
    let settings = Arc::new(Hearing(Mutex::default(), came, Mutex::default()));
    let talia = Talia::with(home.path("used"), Want::ready(settings)).await;
    talia.sql(OWN).await;
    let merged = talia.merge(&home).await;
    assert_eq!(merged.settings, ["threadGroupsEnabled"]);
    let account = "Pilot at work (GitHub Copilot)";
    assert_eq!(merged.accounts_not_run, [account]);
    let titles: Vec<&str> = { merged.unrunnable.iter() }
        .map(|thread| thread.title.as_str())
        .collect();
    assert_eq!(titles, ["Done with", "Pinned"]);
    let text = merged.to_string();
    let unknown = "talia does not have this setting (1):\n    aNewerSetting\n";
    for said in [said, unknown] {
        assert!(text.contains(said), "{said} is not in {text}");
    }
    assert!(!text.contains("pilot.environment"), "{text}");
    // What is here already is not said again.
    assert_eq!(talia.merge(&home).await.unrunnable, []);

    let text = home.import().await.unwrap().to_string();
    let unknown = "as talia does not have this setting:\n  aNewerSetting\n";
    for said in [said, unknown] {
        assert!(text.contains(said), "{said} is not in {text}");
    }
    assert!(!text.contains("pilot.environment"), "{text}");
}

/// Where the key of the made-up account belongs.
const WORK_KEY: &str = "providerInstances.claude_work.environment.WORK_KEY";

/// The keys are read in the other home itself, only when somebody said so, and
/// nobody has to enter one that came.
#[tokio::test(flavor = "multi_thread")]
async fn keys_come_only_when_they_are_asked_for() {
    let home = unpacked(NEWEST);
    // The same account has a token too.
    let file = home.from().join("userdata/settings.json");
    let mut of_app: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let variables = &mut of_app["providerInstances"]["claude_work"]["environment"];
    let token = json!({"name": "WORK_TOKEN", "value": "", "sensitive": true,
        "valueRedacted": true});
    variables.as_array_mut().unwrap().push(token);
    std::fs::write(&file, of_app.to_string()).unwrap();
    let token = "providerInstances.claude_work.environment.WORK_TOKEN".to_owned();

    let settings = Arc::new(Hearing::default());
    let talia = Talia::with(home.to(), Want::ready(settings.clone())).await;
    let before = contents(&home.from());
    let look = talia.merger.look(&home.from()).await.unwrap();
    assert_eq!(look.api_keys, [WORK_KEY]);
    assert!(look.keys.len() > 1);
    let to_enter = |merged: &Merged| -> Vec<String> {
        let keys = merged.steps.iter().filter(|step| step.id == "keys");
        keys.flat_map(|step| step.names.clone()).collect()
    };
    let merged = talia.merge(&home).await;
    assert_eq!(merged.keys, None);
    assert!(to_enter(&merged).contains(&WORK_KEY.to_owned()));

    let keys = Some(look.api_keys.clone());
    let with_keys = talia.merger.merge_with(home.from(), keys, Box::new(|_| {}));
    let merged = with_keys.await.unwrap();
    assert!(!to_enter(&merged).contains(&WORK_KEY.to_owned()));
    // It is no key that comes, and still missing, also after a second import.
    assert!(to_enter(&merged).contains(&token));
    let report = merged.to_string();
    assert!(report.contains("API keys that came."), "{report}");
    assert!(report.contains("API keys that did not come,"), "{report}");
    assert!(!report.contains("has no API key"), "{report}");
    let state = std::fs::canonicalize(home.from()).unwrap().join("userdata");
    let told = Some((state, look.api_keys));
    assert_eq!(*settings.2.lock().unwrap(), [None, told]);
    assert!(changed(&before, &contents(&home.from())).is_empty());

    // Where the look found none, none is looked for.
    let none = talia
        .merger
        .merge_with(home.from(), Some(Vec::new()), Box::new(|_| {}));
    let report = none.await.unwrap().to_string();
    assert!(report.contains("has no API key"), "{report}");
    assert_eq!(settings.2.lock().unwrap().last(), Some(&None));

    // Nobody can say so of settings that cannot be read at all.
    std::fs::write(&file, "{").unwrap();
    let unread = talia
        .merger
        .merge_with(home.from(), Some(Vec::new()), Box::new(|_| {}));
    let report = unread.await.unwrap().to_string();
    assert!(report.contains("No API key came"), "{report}");
    assert!(!report.contains("has no API key"), "{report}");
}

/// The person let them come for one thread, from the app that is at its usual
/// place, and once.
#[tokio::test(flavor = "multi_thread")]
async fn a_word_for_the_keys_is_for_one_thread_and_the_usual_home() {
    let (home, other) = (unpacked(NEWEST), unpacked(NEWEST));
    let settings = Arc::new(Hearing::default());
    let talia = Talia::with(home.to(), Want::ready(settings.clone())).await;
    let (port, allowed) = talia.merger.port(Some(home.from()));
    let keys = async |from: &Path, thread: &str| port.look(from, thread).await.unwrap().keys;
    let wanted = [WORK_KEY.to_owned()];
    let (usual, other) = (home.from(), other.from());

    assert_eq!(keys(&usual, "one").await, None);
    allowed.give("one");
    assert_eq!(keys(&usual, "two").await, None);
    assert_eq!(keys(&other, "one").await, None);
    let look = port.look(&usual, "one").await.unwrap();
    assert_eq!(look.keys.as_deref(), Some(&wanted[..]));
    assert!(look.question.contains(WORK_KEY), "{}", look.question);
    // Whoever agreed to keys gets them, or nothing.
    for (from, thread) in [(&usual, "two"), (&other, "one")] {
        let refused = port.bring(from, thread, Some(&wanted)).await;
        let why = refused.err().unwrap().to_string();
        assert!(why.contains("Nothing was imported"), "{why}");
    }
    assert_eq!(settings.2.lock().unwrap().len(), 0);

    // An import that fails is tried again as it was.
    let database = usual.join("userdata/statev2.sqlite");
    let whole = std::fs::read(&database).unwrap();
    std::fs::write(&database, "no database").unwrap();
    assert!(port.bring(&usual, "one", Some(&wanted)).await.is_err());
    std::fs::write(&database, whole).unwrap();
    assert_eq!(keys(&usual, "one").await.as_deref(), Some(&wanted[..]));

    port.bring(&usual, "one", Some(&wanted)).await.unwrap();
    let state = std::fs::canonicalize(&usual).unwrap().join("userdata");
    let told = Some((state, wanted.to_vec()));
    assert_eq!(*settings.2.lock().unwrap(), [told]);
    assert_eq!(keys(&usual, "one").await, None);
}

/// Settings that cannot read those of the other app.
struct Unread;

#[async_trait::async_trait]
impl SettingsWriter for Unread {
    async fn update(&self, _: Value) -> Result<Arc<talia_contracts::ServerSettings>, Cause> {
        Err(cause("nobody changes them"))
    }

    async fn hold_pulls(&self, _: &[String]) -> Result<bool, Cause> {
        Ok(false)
    }

    async fn take_in(
        &self,
        _: &Path,
        _: &BTreeMap<String, String>,
        _: &BTreeSet<String>,
        _: Option<KeysToTake<'_>>,
    ) -> Result<SettingsTaken, Cause> {
        Ok(SettingsTaken {
            settings_failed: Some("at one place".to_owned()),
            ..SettingsTaken::default()
        })
    }
}

/// It would be a guess that the other app has none.
#[tokio::test(flavor = "multi_thread")]
async fn keys_that_nobody_could_look_for_are_not_said_to_be_missing() {
    let home = unpacked(NEWEST);
    let talia = Talia::with(home.to(), Want::ready(Arc::new(Unread))).await;
    let keys = Some(vec![WORK_KEY.to_owned()]);
    let merging = talia.merger.merge_with(home.from(), keys, Box::new(|_| {}));
    let report = merging.await.unwrap().to_string();
    assert!(report.contains("No API key came"), "{report}");
    assert!(!report.contains("has no API key"), "{report}");
    let steps = "Enter these keys again";
    assert!(report.contains(steps), "{report}");
}

/// Nobody knows then what was removed here.
#[tokio::test(flavor = "multi_thread")]
async fn a_note_that_cannot_be_read_stops_it() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    let note = talia.home.join("userdata/imported.json");
    std::fs::write(&note, "{").unwrap();
    let before = all(&talia.db());
    let looked = talia.merger.look(&home.from()).await.unwrap();
    assert!(looked.refused.unwrap().contains("imported.json"));
    let refused = talia.merger.merge(home.from(), Box::new(|_| {})).await;
    assert!(
        matches!(refused, Err(Error::UnreadableNote(_))),
        "{refused:?}"
    );
    assert_eq!(all(&talia.db()), before);
    assert_eq!(std::fs::read_to_string(&note).unwrap(), "{");
    talia.assert_tidy();
}

/// The import of another home was cut off: it can go on later, and what this
/// one says is about this one.
#[tokio::test(flavor = "multi_thread")]
async fn an_import_from_elsewhere_that_was_cut_off_waits() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    let journal = talia.home.join("userdata/importing.json");
    let other = json!([{
        "source": "/another/home",
        "startedAt": "2026-12-24T00:00:00.000Z",
        "backup": talia.home.join("userdata/statev2.sqlite.before-import-20261224T000000"),
    }]);
    std::fs::write(&journal, other.to_string()).unwrap();
    let merged = talia.merge(&home).await;
    assert_eq!(merged.went_on_after, None);
    assert!(
        !merged
            .backup
            .ends_with("statev2.sqlite.before-import-20261224T000000")
    );
    let left: Value = serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    assert_eq!(left, other);
}

/// The rows of a thread and the word of it are two writes.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_nobody_was_told_of_is_told() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    talia.merge(&home).await;
    talia
        .sql(
            "DELETE FROM orchestration_events WHERE stream_id IN ('made-long', 'made-archived');
             UPDATE orchestration_v2_projection_threads SET payload_json = '{\"id\": 1}'
             WHERE thread_id = 'made-archived';",
        )
        .await;
    let told = "SELECT count(*) FROM orchestration_events
         WHERE aggregate_kind = 'thread' AND stream_id IN ('made-long', 'made-pinned')";
    assert_eq!(talia.count(told), 1);
    let journal = talia.home.join("userdata/importing.json");
    let cut_off = json!([{"source": home.from(), "startedAt": "x", "backup": "/x"}]);
    std::fs::write(&journal, cut_off.to_string()).unwrap();
    // The one that was told of is not told of again, and one that cannot be read
    // here stops nothing.
    let merged = talia.merge(&home).await;
    assert_eq!(talia.count(told), 2);
    let why = "its records are here, but the apps could not be told of it";
    assert_eq!(reasons(&merged), [("Put away", why)]);
}

/// The disk is full in the middle. What is there is whole, and the next import
/// brings the rest.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_stops_it_between_two_threads() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    let own = all(&talia.db());
    let store = talia.store.clone();
    let progress = move |step: &str| {
        if !step.starts_with("Bringing thread 3 ") {
            return;
        }
        let full = store.exclusive(|conn| {
            let pages: i64 = conn.query_row("PRAGMA main.page_count", [], |row| row.get(0))?;
            let set = format!("PRAGMA main.max_page_count = {}", pages + 50);
            conn.query_row(&set, [], |row| row.get::<_, i64>(0))?;
            // Nor is there any room in what it may still take.
            conn.execute_batch("CREATE TABLE filler (text TEXT)")?;
            while conn
                .execute("INSERT INTO filler VALUES (zeroblob(3000))", [])
                .is_ok()
            {}
            Ok::<_, talia_store::Error>(())
        });
        tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(full)).unwrap();
    };
    let failed = talia.merger.merge(home.from(), Box::new(progress)).await;
    let error = failed.unwrap_err();
    assert!(matches!(error, Error::FilledHere(_)), "{error}");
    let came =
        "SELECT count(*) FROM orchestration_v2_projection_threads WHERE thread_id <> 'own-thread'";
    // One that is small may still have found room.
    let came = talia.count(came);
    assert!((2..7).contains(&came), "{came}");

    talia
        .store
        .exclusive(|conn| {
            conn.query_row("PRAGMA main.max_page_count = 1000000", [], |_| Ok(()))?;
            conn.execute_batch("DROP TABLE filler")?;
            Ok::<_, talia_store::Error>(())
        })
        .await
        .unwrap();
    let merged = talia.merge(&home).await;
    assert_eq!(
        (merged.threads as i64, merged.threads_here as i64),
        (7 - came, came)
    );
    assert!(merged.is_complete(), "{merged}");
    assert_eq!(all(&connect(&merged.backup)), own);
    talia.assert_tidy();
}

/// Two imports at once would take each other's copy for one that was left.
#[tokio::test(flavor = "multi_thread")]
async fn one_import_at_a_time() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    let (merger, from) = (Arc::clone(&talia.merger), home.from());
    let second = Arc::new(Mutex::new(None));
    let told = Arc::clone(&second);
    let progress = move |step: &str| {
        if step.starts_with("Bringing projects") {
            let (merger, from) = (Arc::clone(&merger), from.clone());
            let results = tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current().block_on(async {
                    let looked = merger.look(&from).await.unwrap();
                    (looked, merger.merge(from, Box::new(|_| {})).await)
                })
            });
            *told.lock().unwrap() = Some(results);
        }
    };
    let merged = talia.hearing(&home, Box::new(progress)).await;
    assert!(merged.threads > 0);
    let (looked, refused) = second.lock().unwrap().take().unwrap();
    let why = looked.refused.unwrap();
    assert!(why.contains("Another import"), "{why}");
    assert!(matches!(refused, Err(Error::Importing(_))), "{refused:?}");
}

const DIE_AT: &str = "TALIA_TEST_DIE_AT";
const DIE_IN: &str = "TALIA_TEST_DIE_IN";

/// The process that [`an_import_that_is_killed_goes_on`] starts: an import that
/// is cut off at a step, without anything being closed.
#[tokio::test(flavor = "multi_thread")]
async fn child_that_is_killed() {
    let (Ok(at), Some(home)) = (std::env::var(DIE_AT), std::env::var_os(DIE_IN)) else {
        return;
    };
    let home = PathBuf::from(home);
    let talia = Talia::on(home.join("to")).await;
    let progress = move |step: &str| {
        if step == at {
            std::process::abort();
        }
    };
    let merged = talia.merger.merge(home.join("from"), Box::new(progress));
    panic!("it lived: {:?}", merged.await);
}

/// Kills a process with an import at every step of it, and imports again.
#[tokio::test(flavor = "multi_thread")]
async fn an_import_that_is_killed_goes_on() {
    let home = unpacked(NEWEST);
    let talia = Talia::of(&home).await;
    let own = all(&talia.db());
    let steps = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&steps);
    let progress = move |step: &str| heard.lock().unwrap().push(step.to_owned());
    talia.hearing(&home, Box::new(progress)).await;
    let whole = all(&talia.db());
    talia.store.close().await;
    let steps = std::mem::take(&mut *steps.lock().unwrap());
    let threads = steps
        .iter()
        .filter(|step| step.starts_with("Bringing thread"));
    assert!(threads.count() > 4, "{steps:?}");

    for (nth, step) in steps.iter().enumerate() {
        let home = unpacked(NEWEST);
        let talia = Talia::of(&home).await;
        talia.store.close().await;
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "merge::child_that_is_killed", "--nocapture"])
            .env(DIE_AT, step)
            .env(DIE_IN, home.path(""))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&child.stderr);
        assert!(
            !child.status.success() && !said.contains("it lived"),
            "{step}: {said}"
        );

        // Only whole threads, and nothing else is touched.
        let talia = Talia::on(home.to()).await;
        let cut = all(&talia.db());
        for (table, rows) in &cut {
            for row in rows {
                assert!(whole[table].contains(row), "{step}: {table} has {row}");
            }
            for row in &own[table] {
                assert!(rows.contains(row), "{step}: {table} lost {row}");
            }
        }
        let ids = |all: &BTreeMap<String, Vec<String>>| -> Vec<String> {
            { all["orchestration_v2_projection_threads"].iter() }
                .map(|row| {
                    let row: Value = serde_json::from_str(row).unwrap();
                    row["thread_id"].as_str().unwrap().to_owned()
                })
                .collect()
        };
        let came = ids(&cut);
        for table in OF_THREADS
            .iter()
            .filter(|table| !table.contains("provider_session"))
        {
            let of_those = |rows: &Vec<String>| -> Vec<String> {
                let has = |row: &&String| {
                    let row: Value = serde_json::from_str(row).unwrap();
                    let id = row.get("thread_id").or(row.get("target_thread_id"));
                    came.contains(&id.unwrap().as_str().unwrap().to_owned())
                };
                rows.iter().filter(has).cloned().collect()
            };
            assert_eq!(
                of_those(&cut[*table]),
                of_those(&whole[*table]),
                "{step}: {table}"
            );
        }

        let journal = home.to().join("userdata/importing.json");
        let first: Option<Value> = { std::fs::read(&journal).ok() }
            .map(|bytes| serde_json::from_slice::<Value>(&bytes).unwrap()[0].take());
        assert_eq!(
            cut != own,
            first.is_some() && cut != own,
            "{step}: rows before the journal"
        );
        let merged = talia.merge(&home).await;
        assert_eq!(merged.went_on_after.is_some(), first.is_some(), "{step}");
        assert!(merged.is_complete(), "{step}: {merged}");
        assert_eq!(
            merged.threads + merged.threads_here,
            ids(&whole).len() - 1,
            "{step}"
        );
        assert_eq!(all(&talia.db()), whole, "{step}");
        talia.assert_tidy();
        // The database from before the one that was cut off is still there, and
        // is the one that the report names.
        if let Some(first) = first {
            let backup = first["backup"].as_str().unwrap();
            assert_eq!(merged.backup, Path::new(backup), "{step}");
        }
        assert_eq!(
            all(&connect(&merged.backup)),
            own,
            "{step}: the backup of step {nth}"
        );
        talia.store.close().await;
    }
}
