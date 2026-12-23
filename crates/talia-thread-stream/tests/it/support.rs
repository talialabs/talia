//! What the tests of this crate share.

use std::path::Path;

use serde_json::Value;
use sha2::{Digest as _, Sha256};
use talia_store::rusqlite::params_from_iter;
use talia_store::rusqlite::types::Value as Sql;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;

/// A store in a directory of its own, holding `rows`.
pub async fn database(rows: &Value) -> anyhow::Result<(TempDir, Store)> {
    let directory = tempfile::tempdir()?;
    let store = open(directory.path(), rows).await?;
    Ok((directory, store))
}

/// The store at `state`, with `rows` put in.
pub async fn open(state: &Path, rows: &Value) -> anyhow::Result<Store> {
    let store = Store::open(Options::new(StateDir::new(state))).await?;
    let mut tables: Vec<(String, Vec<Vec<Sql>>)> = Vec::new();
    for (name, table) in rows.as_object().into_iter().flatten() {
        let rows = table
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| {
                row.as_array()
                    .into_iter()
                    .flatten()
                    .map(|value| match value {
                        Value::Null => Sql::Null,
                        Value::String(text) => Sql::Text(text.clone()),
                        Value::Number(number) => match number.as_i64() {
                            Some(integer) => Sql::Integer(integer),
                            None => Sql::Real(number.as_f64().unwrap_or_default()),
                        },
                        other => Sql::Text(other.to_string()),
                    })
                    .collect()
            })
            .collect();
        tables.push((name.clone(), rows));
    }
    // Triggers keep the counts; upstream's own rows go in last and replace.
    tables.sort_by_key(|(name, _)| name.ends_with("_counts") || name.ends_with("_buckets"));
    store
        .write(move |tx| {
            for (name, rows) in tables {
                let Some((columns, rows)) = rows.split_first() else {
                    continue;
                };
                let columns: Vec<String> = columns
                    .iter()
                    .map(|column| match column {
                        Sql::Text(column) => column.clone(),
                        _ => String::new(),
                    })
                    .collect();
                let sql = format!(
                    "INSERT OR REPLACE INTO {name} ({}) VALUES ({})",
                    columns.join(", "),
                    vec!["?"; columns.len()].join(", ")
                );
                for row in rows {
                    tx.execute(&sql, params_from_iter(row))?;
                }
            }
            Ok::<_, talia_store::Error>(())
        })
        .await?;
    Ok(store)
}

/// What talia says of a turn item beside the pinned upstream, as upstream's
/// redesign does (talia-timeline compares the values with the redesign's).
const OF_THE_REDESIGN: [&str; 3] = ["failedTestCount", "additions", "deletions"];

/// Where two values first differ.
pub fn difference(expected: &Value, actual: &Value, path: &str) -> Option<String> {
    match (expected, actual) {
        (Value::Object(left), Value::Object(right)) => {
            for (key, value) in left {
                let path = format!("{path}.{key}");
                let Some(other) = right.get(key) else {
                    return Some(format!("{path}: missing, expected {}", short(value)));
                };
                if let Some(found) = difference(value, other, &path) {
                    return Some(found);
                }
            }
            let compared = || {
                right.keys().filter(|key| {
                    left.contains_key(*key) || !OF_THE_REDESIGN.contains(&key.as_str())
                })
            };
            if let Some(extra) = compared().find(|key| !left.contains_key(*key)) {
                return Some(format!(
                    "{path}.{extra}: unexpected {}",
                    short(&right[extra])
                ));
            }
            (!left.keys().eq(compared())).then(|| {
                format!(
                    "{path}: key order {:?}, expected {:?}",
                    right.keys().collect::<Vec<_>>(),
                    left.keys().collect::<Vec<_>>()
                )
            })
        }
        (Value::Array(left), Value::Array(right)) => {
            for (index, (value, other)) in left.iter().zip(right).enumerate() {
                if let Some(found) = difference(value, other, &format!("{path}[{index}]")) {
                    return Some(found);
                }
            }
            (left.len() != right.len())
                .then(|| format!("{path}: {} entries, expected {}", right.len(), left.len()))
        }
        _ => (expected != actual)
            .then(|| format!("{path}: {}, expected {}", short(actual), short(expected))),
    }
}

fn short(value: &Value) -> String {
    let text = value.to_string();
    text.chars().take(160).collect()
}

/// The command output recordings keep a long text as its length and hash.
pub fn kept(text: &str) -> Value {
    let units = text.encode_utf16().count();
    if units <= 500 {
        return text.into();
    }
    let hash = Sha256::digest(text.as_bytes());
    let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    serde_json::json!({ "units": units, "sha256": hex })
}
