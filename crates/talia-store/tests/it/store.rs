//! The writer thread, the readers and what they promise.

use std::sync::mpsc;

use talia_store::rusqlite::Connection;
use talia_store::{Error, Query, Store};
use tempfile::TempDir;

use crate::{number, open, script};

async fn with_table(directory: &TempDir) -> Store {
    let store = open(directory).await;
    script(&store, "CREATE TABLE t (n INTEGER NOT NULL)").await;
    store
}

fn insert(store: &Store, n: i64) -> impl Future<Output = Result<(), Error>> + use<> {
    store.write(move |tx| {
        tx.run("INSERT INTO t VALUES (?1)", [n])?;
        Ok(())
    })
}

fn all(conn: &Connection) -> Result<Vec<i64>, Error> {
    let mut statement = conn.prepare("SELECT n FROM t ORDER BY rowid")?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[tokio::test]
async fn writes_in_the_order_of_the_calls_and_publishes_in_commit_order() {
    let directory = TempDir::new().unwrap();
    let store = with_table(&directory).await;
    let (publish, published) = mpsc::channel();
    let writes: Vec<_> = (0..50)
        .map(|n| {
            let publish = publish.clone();
            store.write(move |tx| -> Result<(), Error> {
                tx.run("INSERT INTO t VALUES (?1)", [n])?;
                tx.after_commit(move || publish.send(n).unwrap());
                Ok(())
            })
        })
        .collect();
    // The last is awaited first, and the hooks of all have run by then.
    for write in writes.into_iter().rev() {
        write.await.unwrap();
    }
    assert_eq!(store.read(all).await.unwrap(), (0..50).collect::<Vec<_>>());
    drop(publish);
    assert_eq!(
        published.iter().collect::<Vec<_>>(),
        (0..50).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn an_error_or_a_panic_rolls_back_and_the_writer_goes_on() {
    let directory = TempDir::new().unwrap();
    let store = with_table(&directory).await;
    let (publish, published) = mpsc::channel();

    let failed = publish.clone();
    let error = store
        .write(move |tx| -> Result<(), Error> {
            tx.run("INSERT INTO t VALUES (1)", [])?;
            tx.after_commit(move || failed.send(1).unwrap());
            tx.run("INSERT INTO t VALUES (NULL)", [])?;
            Ok(())
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("NOT NULL"), "{error}");

    let panicked = publish.clone();
    let error = store
        .write(move |tx| -> Result<(), Error> {
            tx.run("INSERT INTO t VALUES (2)", [])?;
            tx.after_commit(move || panicked.send(2).unwrap());
            panic!("on purpose")
        })
        .await
        .unwrap_err();
    assert!(matches!(&error, Error::Panicked(message) if message == "on purpose"));

    let ended = store
        .write(|tx| -> Result<(), Error> { Ok(tx.execute_batch("COMMIT")?) })
        .await;
    assert!(matches!(ended, Err(Error::TransactionEnded)));

    insert(&store, 3).await.unwrap();
    assert_eq!(store.read(all).await.unwrap(), [3]);
    drop(publish);
    assert_eq!(published.try_iter().count(), 0);
}

#[tokio::test]
async fn a_savepoint_undoes_only_its_own_part() {
    let directory = TempDir::new().unwrap();
    let store = with_table(&directory).await;
    let (publish, published) = mpsc::channel();
    store
        .write(move |tx| -> Result<(), Error> {
            tx.run("INSERT INTO t VALUES (1)", [])?;
            let kept = publish.clone();
            tx.savepoint(|tx| -> Result<(), Error> {
                tx.run("INSERT INTO t VALUES (2)", [])?;
                tx.after_commit(move || kept.send(2).unwrap());
                Ok(())
            })?;
            let undone = tx.savepoint(|tx| -> Result<(), Error> {
                tx.run("INSERT INTO t VALUES (3)", [])?;
                tx.after_commit(move || publish.send(3).unwrap());
                tx.run("INSERT INTO t VALUES (NULL)", [])?;
                Ok(())
            });
            assert!(undone.is_err());
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(store.read(all).await.unwrap(), [1, 2]);
    assert_eq!(published.iter().collect::<Vec<_>>(), [2]);
}

#[tokio::test]
async fn closing_finishes_what_was_submitted_and_refuses_the_rest() {
    let directory = TempDir::new().unwrap();
    let store = with_table(&directory).await;
    // Dropped unawaited: it still runs.
    let dropped = insert(&store, 1);
    drop(dropped);
    let pending = insert(&store, 2);
    store.clone().close().await;
    pending.await.unwrap();
    assert!(matches!(insert(&store, 3).await, Err(Error::Closed)));
    assert!(matches!(store.read(all).await, Err(Error::Closed)));

    let store = open(&directory).await;
    assert_eq!(store.read(all).await.unwrap(), [1, 2]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readers_see_whole_transactions_while_the_writer_writes() {
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    script(
        &store,
        "CREATE TABLE account (id INTEGER PRIMARY KEY, balance INTEGER NOT NULL);
         INSERT INTO account VALUES (1, 1000), (2, 0);",
    )
    .await;

    // A read that stays open holds no write up, and keeps its snapshot.
    let (began, begins) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let held = store.read(move |conn| -> Result<(i64, i64), Error> {
        let balance =
            || conn.query_row("SELECT balance FROM account WHERE id = 2", [], |r| r.get(0));
        let first = balance()?;
        began.send(()).unwrap();
        released.recv().unwrap();
        Ok((first, balance()?))
    });
    tokio::task::spawn_blocking(move || begins.recv().unwrap())
        .await
        .unwrap();

    let transfers = async {
        for _ in 0..500 {
            store
                .write(|tx| -> Result<(), Error> {
                    tx.run("UPDATE account SET balance = balance - 1 WHERE id = 1", [])?;
                    tx.run("UPDATE account SET balance = balance + 1 WHERE id = 2", [])?;
                    Ok(())
                })
                .await
                .unwrap();
        }
    };
    let checks = || async {
        for _ in 0..500 {
            let total = number(&store, "SELECT SUM(balance) FROM account").await;
            assert_eq!(total, 1000);
        }
    };
    tokio::join!(transfers, checks(), checks(), checks());

    release.send(()).unwrap();
    assert_eq!(held.await.unwrap(), (0, 0));
    assert_eq!(
        number(&store, "SELECT balance FROM account WHERE id = 2").await,
        500
    );
}

#[tokio::test]
async fn a_reader_cannot_write_and_survives_a_panic() {
    let directory = TempDir::new().unwrap();
    let store = with_table(&directory).await;
    let written = store
        .read(|conn| -> Result<(), Error> { Ok(conn.execute_batch("INSERT INTO t VALUES (1)")?) })
        .await;
    assert!(written.is_err());
    for _ in 0..8 {
        let panicked = store
            .read(|_| -> Result<(), Error> { panic!("on purpose") })
            .await;
        assert!(matches!(panicked, Err(Error::Panicked(_))));
    }
    assert!(store.read(all).await.unwrap().is_empty());
}

#[tokio::test]
async fn returns_free_pages() {
    let directory = TempDir::new().unwrap();
    let store = open(&directory).await;
    script(
        &store,
        "CREATE TABLE big (data BLOB);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100)
         INSERT INTO big SELECT zeroblob(4000) FROM n;
         DELETE FROM big;",
    )
    .await;
    let free = number(&store, "PRAGMA freelist_count").await;
    assert!(free > 50, "{free}");
    assert_eq!(store.reclaim_free_pages().await.unwrap(), free);
    assert_eq!(number(&store, "PRAGMA freelist_count").await, 0);
    assert_eq!(store.reclaim_free_pages().await.unwrap(), 0);
}
