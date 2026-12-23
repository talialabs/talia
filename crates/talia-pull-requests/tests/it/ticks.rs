//! Files ticked as viewed on a host with no ticks of its own, which the server
//! keeps: each script of `upstream/` records what upstream answered and the
//! rows it was left with (its "viewed" cases).

use serde_json::{Value, json};
use talia_pull_requests::Listing;
use talia_store::{Options, StateDir, Store};

/// The columns of one tick, as the recording names them.
const SCOPED: [&str; 7] = [
    "provider",
    "host",
    "repository",
    "number",
    "viewer",
    "path",
    "revision",
];

/// A store of its own, with the ticks a case starts with.
pub struct Ticks {
    _directory: tempfile::TempDir,
    pub store: Store,
}

impl Ticks {
    pub async fn seeded(case: &Value) -> anyhow::Result<Self> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(Options::new(StateDir::new(directory.path()))).await?;
        for mark in case["marks"].as_array().unwrap() {
            let values: Vec<_> = SCOPED.iter().map(|column| mark[*column].clone()).collect();
            let written = store.write(move |tx| -> Result<(), talia_store::Error> {
                let text = |at: usize| values[at].as_str().map(str::to_owned);
                tx.execute(
                    "INSERT INTO pull_request_files_viewed
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, '2026-01-01T00:00:00.000Z')",
                    (
                        text(0),
                        text(1),
                        text(2),
                        values[3].as_i64(),
                        text(4),
                        text(5),
                        text(6),
                    ),
                )?;
                Ok(())
            });
            written.await?;
        }
        Ok(Self {
            _directory: directory,
            store,
        })
    }

    /// Takes each step of `case` on `listing`, which writes to this store,
    /// and holds the answers and the rows left to upstream's.
    pub async fn take(&self, listing: &Listing, case: &Value) -> anyhow::Result<()> {
        let name = case["name"].as_str().unwrap();
        for step in case["steps"].as_array().unwrap() {
            let input = &step["input"];
            let said = match step["method"].as_str().unwrap() {
                "filesViewed" => listing.files_viewed(input).await,
                _ => listing.set_files_viewed(input).await.map(|()| Value::Null),
            };
            let said = match said {
                Ok(found) => json!({ "ok": found }),
                Err(error) => json!({ "error": error }),
            };
            assert_eq!(said, step["answer"], "{name}");
        }
        let mut theirs = case["rows"].as_array().unwrap().clone();
        theirs.sort_by_key(order);
        let mut ours = self.rows().await?;
        ours.sort_by_key(order);
        assert_eq!(ours, theirs, "{name}");
        Ok(())
    }

    async fn rows(&self) -> anyhow::Result<Vec<Value>> {
        let read = self
            .store
            .read(|conn| -> Result<Vec<Value>, talia_store::Error> {
                let mut statement = conn.prepare(
                    "SELECT provider, host, repository, number, viewer, path, revision
                     FROM pull_request_files_viewed",
                )?;
                let rows = statement.query_map([], |row| {
                    Ok(json!({
                        "provider": row.get::<_, String>(0)?,
                        "host": row.get::<_, String>(1)?,
                        "repository": row.get::<_, String>(2)?,
                        "number": row.get::<_, i64>(3)?,
                        "viewer": row.get::<_, String>(4)?,
                        "path": row.get::<_, String>(5)?,
                        "revision": row.get::<_, Option<String>>(6)?,
                    }))
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            });
        Ok(read.await?)
    }
}

fn order(row: &Value) -> (String, String) {
    (row["viewer"].to_string(), row["path"].to_string())
}
