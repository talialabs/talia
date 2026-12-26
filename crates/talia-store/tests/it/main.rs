// Test helpers are not `#[test]` functions, where clippy allows `unwrap`.
#![allow(clippy::unwrap_used)]

mod ahead;
mod backup;
mod doctor;
mod dump;
mod histories;
mod measure;
mod ownership;
mod parity;
mod reclaim;
mod store;

use talia_store::rusqlite::Connection;
use talia_store::{Error, Options, StateDir, Store};
use tempfile::TempDir;

fn options(directory: &TempDir) -> Options {
    Options::new(StateDir::new(directory.path()))
}

/// A store migrated only through `at`.
async fn open_at(directory: &TempDir, at: u32) -> talia_store::Result<Store> {
    let mut options = options(directory);
    options.migrate_through = at;
    Store::open(options).await
}

async fn open(directory: &TempDir) -> Store {
    Store::open(options(directory)).await.unwrap()
}

/// Runs statements outside a transaction.
async fn script(store: &Store, sql: impl Into<String>) {
    let sql = sql.into();
    store
        .exclusive(move |conn| -> Result<(), Error> { Ok(conn.execute_batch(&sql)?) })
        .await
        .unwrap();
}

/// The first column of the first row, read beside the writer.
async fn number(store: &Store, sql: &'static str) -> i64 {
    store
        .read(move |conn: &Connection| -> Result<i64, Error> {
            Ok(conn.query_row(sql, [], |row| row.get(0))?)
        })
        .await
        .unwrap()
}
