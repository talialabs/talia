//! Which places in the log a client may go on from, over starts and a backup that is put back.

use std::path::Path;
use std::sync::Arc;

use talia_app::{Phase, Registry};
use talia_kernel::testing::env;
use talia_kernel::{Env, EventSink as _, LogRuns, Write};
use talia_log::{Log, LogFeature};
use talia_store::rusqlite::params;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

use crate::harness::{TestFold, note};

/// A run of the server that writes this many events. The names of the runs differ as `env` counts them.
async fn run(folder: &Path, env: &Env, events: u32) -> Arc<LogRuns> {
    let store = Store::open(Options::new(StateDir::new(folder)))
        .await
        .unwrap();
    let mut app = Registry::new();
    app.provides::<Store>(Arc::new(store.clone()));
    app.provides::<Env>(Arc::new(env.clone()));
    app.add(&LogFeature);
    let runs = app.needs::<LogRuns>();
    let app = app.finish().ok().unwrap();
    for (phase, _, start) in &app.start {
        if *phase == Phase::Configure {
            start(CancellationToken::new()).await.unwrap();
        }
    }
    if events > 0 {
        // The read tables are not what this is about.
        let log = Log::with_tables(store.clone(), env.clone(), Arc::new(TestFold::default()));
        let thread = format!("thread:{}", env.uuids.v4());
        let events = (0..events).map(|n| note(&thread, n)).collect();
        let write = Write {
            events,
            ..Write::default()
        };
        log.write(write).await.unwrap();
    }
    let runs = Arc::clone(runs.get());
    store.close().await;
    runs
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}

#[tokio::test]
async fn a_place_that_a_restored_backup_never_reached_is_not_gone_on_from() {
    let (directory, env) = (TempDir::new().unwrap(), env());
    let (live, backup) = (
        directory.path().join("live"),
        directory.path().join("backup"),
    );
    std::fs::create_dir_all(&live).unwrap();
    let first = run(&live, &env, 2).await;
    let first = first.name().unwrap().to_owned();
    copy(&live, &backup);

    // A start alone takes no place away, also one that a client has from the run before.
    let second = run(&live, &env, 3).await;
    let name = second.name().unwrap().to_owned();
    assert_ne!(name, first);
    assert!(second.holds(2, Some(&first)) && second.holds(5, Some(&name)));
    assert!(
        !second.holds(3, Some(&first)),
        "the first run wrote only two"
    );

    std::fs::remove_dir_all(&live).unwrap();
    copy(&backup, &live);
    // It writes more than were lost, so that the numbers alone say nothing.
    let third = run(&live, &env, 9).await;
    assert!(third.holds(2, Some(&first)), "what is in the backup");
    for lost in 1..=5 {
        assert!(!third.holds(lost, Some(&name)), "{lost}");
    }
    assert!(
        third.holds(5, None),
        "an older client is believed, as before"
    );
    assert!(third.holds(11, third.name()));
}

#[tokio::test]
async fn a_thousand_runs_are_remembered() {
    let (directory, env) = (TempDir::new().unwrap(), env());
    let first = run(directory.path(), &env, 1).await;
    let first = first.name().unwrap().to_owned();
    let count = "SELECT count(*) FROM orchestration_v2_projection_metadata
        WHERE projection_name LIKE 'event-log-run:%'";
    let store = Store::open(Options::new(StateDir::new(directory.path())))
        .await
        .unwrap();
    let write = store.write(move |tx| -> Result<(), talia_store::Error> {
        for n in 0..998 {
            tx.execute(
                "INSERT INTO orchestration_v2_projection_metadata
                  (projection_name, schema_version, last_sequence, updated_at) VALUES (?1, 1, 1, '')",
                params![format!("event-log-run:another-{n}")],
            )?;
        }
        Ok(())
    });
    write.await.unwrap();
    store.close().await;
    let last = run(directory.path(), &env, 0).await;
    assert!(last.holds(1, Some(&first)), "it is the thousandth");
    let last = run(directory.path(), &env, 0).await;
    assert!(!last.holds(1, Some(&first)));
    assert!(last.holds(1, Some("another-0")));

    let store = Store::open(Options::new(StateDir::new(directory.path())))
        .await
        .unwrap();
    let kept = store.read(move |conn| -> Result<i64, talia_store::Error> {
        Ok(conn.query_row(count, [], |row| row.get(0))?)
    });
    assert_eq!(kept.await.unwrap(), 1_000);
}
