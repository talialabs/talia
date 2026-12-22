//! Threads in the old format become what upstream's importer makes of them.
//! `fixtures/legacy.json` has the old rows and what upstream left behind
//! (`upstream/legacy.mjs`).

use std::sync::Arc;

use serde_json::Value;
use talia_app::Need;
use talia_import::{Converted, LegacyImporter};
use talia_kernel::{Env, EventSink};
use talia_log::Log;
use talia_model::ThreadId;
use talia_prims::{DateTimeUtc, ManualClock, SystemRandom, Uuids};
use talia_store::{Error, Options, StateDir, Store};

use crate::dump::dump;

struct Old {
    _home: tempfile::TempDir,
    store: Store,
    importer: LegacyImporter,
    /// The database with the old rows and nothing converted.
    before: Value,
}

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/legacy.json")).unwrap()
}

async fn execute(store: &Store, sql: String) {
    store
        .exclusive(move |conn| -> Result<(), Error> { Ok(conn.execute_batch(&sql)?) })
        .await
        .unwrap();
}

async fn old() -> Old {
    let fixture = fixture();
    let now = DateTimeUtc::parse(fixture["now"].as_str().unwrap()).unwrap();
    let home = tempfile::tempdir().unwrap();
    let state = StateDir::new(home.path().join("userdata"));
    let store = Store::open(Options::new(state)).await.unwrap();
    execute(&store, fixture["seed"].as_str().unwrap().to_owned()).await;
    let clock = Arc::new(ManualClock::at(now.millis()));
    let env = Env {
        uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone())),
        clock,
    };
    let sink: Arc<dyn EventSink> = Arc::new(Log::new(store.clone(), env.clone()));
    let importer = LegacyImporter::new(
        Need::ready(Arc::new(store.clone())),
        Need::ready(sink),
        Need::ready(Arc::new(env)),
    );
    let before = dump(&store).await;
    Old {
        _home: home,
        store,
        importer,
        before,
    }
}

/// Every table and word that changed since `before`, against upstream's.
async fn assert_as_upstream(store: &Store, before: &Value, case: &str) {
    let fixture = fixture();
    let expected = &fixture["cases"][case];
    let after = dump(store).await;
    for part in ["tables", "search"] {
        let changed: Vec<&String> = after[part]
            .as_object()
            .unwrap()
            .iter()
            .filter(|(name, rows)| &before[part][name.as_str()] != *rows)
            .map(|(name, _)| name)
            .collect();
        let upstream: Vec<&String> = expected[part].as_object().unwrap().keys().collect();
        assert_eq!(changed, upstream, "{case}: the changed {part}");
        for name in upstream {
            let rows = after[part][name.as_str()].as_array().unwrap();
            let theirs = expected[part][name.as_str()].as_array().unwrap();
            for (at, (row, their)) in rows.iter().zip(theirs).enumerate() {
                let row = without_uuid(row.as_str().unwrap());
                assert_eq!(row, their.as_str().unwrap(), "{case}: {name} row {at}");
            }
            assert_eq!(rows.len(), theirs.len(), "{case}: rows of {name}");
        }
    }
}

/// The repair's event id is random.
fn without_uuid(row: &str) -> String {
    let mark = "metadata-repair:";
    let mut parts = row.split(mark);
    let mut out = parts.next().unwrap().to_owned();
    for part in parts {
        out = out + mark + "<uuid>" + &part[36..];
    }
    out
}

fn converted(summary: &Value) -> Converted {
    Converted {
        threads: summary["importedThreadCount"].as_u64().unwrap(),
        messages: summary["importedMessageCount"].as_u64().unwrap(),
    }
}

#[tokio::test]
async fn converts_as_upstream_does() {
    let old = old().await;
    let cases = &fixture()["cases"];
    let importer = &old.importer;

    let shells = &cases["shells"];
    assert_eq!(importer.pending().await.unwrap(), shells["pending"]);
    let done = importer.reconcile_shells().await.unwrap();
    assert_eq!(done, converted(&shells["summary"]));
    assert_as_upstream(&old.store, &old.before, "shells").await;

    let transcripts = &cases["transcripts"];
    let again = importer.reconcile_shells().await.unwrap();
    assert_eq!(again, converted(&transcripts["again"]));
    let done = importer.pending_transcripts().await;
    assert_eq!(done, converted(&transcripts["summary"]));
    assert_eq!(importer.pending().await.unwrap(), transcripts["pending"]);
    assert_as_upstream(&old.store, &old.before, "transcripts").await;

    let repair = &cases["repair"];
    execute(&old.store, repair["forget"].as_str().unwrap().to_owned()).await;
    let stripped = dump(&old.store).await;
    let done = importer.reconcile_shells().await.unwrap();
    assert_eq!(done, converted(&repair["summary"]));
    assert_as_upstream(&old.store, &stripped, "repair").await;
}

#[tokio::test]
async fn a_conversion_that_stopped_goes_on_and_repeats_nothing() {
    let old = old().await;
    let importer = &old.importer;
    importer.reconcile_shells().await.unwrap();
    let long = ThreadId::new("thread:long").unwrap();

    // In the second batch, whose places are reserved by then.
    execute(
        &old.store,
        "CREATE TRIGGER stop_here BEFORE INSERT ON orchestration_v2_projection_turn_items
         WHEN NEW.ordinal = 52 BEGIN SELECT RAISE(ABORT, 'stopped'); END"
            .to_owned(),
    )
    .await;
    importer.transcript(&long).await.unwrap_err();
    execute(&old.store, "DROP TRIGGER stop_here".to_owned()).await;
    // After the last batch, before the thread is marked.
    execute(
        &old.store,
        "CREATE TRIGGER stop_here BEFORE UPDATE OF transcript_imported_at
         ON orchestration_v2_legacy_imports
         BEGIN SELECT RAISE(ABORT, 'stopped'); END"
            .to_owned(),
    )
    .await;
    importer.transcript(&long).await.unwrap_err();
    execute(&old.store, "DROP TRIGGER stop_here".to_owned()).await;

    let rest = importer.transcript(&long).await.unwrap();
    assert_eq!(
        rest,
        Converted {
            threads: 1,
            messages: 0
        }
    );
    importer.pending_transcripts().await;
    let after = dump(&old.store).await;
    let expected = &fixture()["cases"]["transcripts"]["tables"];
    for table in [
        "orchestration_v2_projection_messages",
        "orchestration_v2_projection_turn_items",
        "orchestration_v2_turn_item_positions",
    ] {
        // The order of writing differs, so the rows without their rowid.
        let sorted = |rows: &Value| {
            let rows = rows.as_array().unwrap().iter();
            let mut rows: Vec<String> = rows
                .map(|row| row.as_str().unwrap().split_once('|').unwrap().1.to_owned())
                .collect();
            rows.sort();
            rows
        };
        assert_eq!(
            sorted(&after["tables"][table]),
            sorted(&expected[table]),
            "{table}"
        );
    }
}

#[tokio::test]
async fn the_old_tables_stay_as_they_were() {
    let old = old().await;
    old.importer.reconcile_shells().await.unwrap();
    old.importer.pending_transcripts().await;
    let after = dump(&old.store).await;
    for table in [
        "projection_projects",
        "projection_threads",
        "projection_thread_messages",
        "projection_thread_pull_requests",
    ] {
        assert!(old.before["tables"][table].is_array(), "{table}");
        assert_eq!(after["tables"][table], old.before["tables"][table]);
    }
}
