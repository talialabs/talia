//! The rows of a home in the middle of its work, which upstream's own server
//! wrote (`upstream/prove --record`): `parity-talk` runs and has a message
//! waiting, `parity-asking` asks for an approval, `parity-tree` is done.
//! `talia-server`'s tests use them too.
#![allow(clippy::unwrap_used, reason = "a test that cannot go on fails")]

use serde_json::Value;
use talia_store::rusqlite::types::Value as Cell;
use talia_store::rusqlite::{Connection, params_from_iter};

pub fn insert(db: &Connection, table: &str, row: &Value) {
    let row = row.as_object().unwrap();
    let names: Vec<&str> = row.keys().map(String::as_str).collect();
    let marks = vec!["?"; names.len()].join(", ");
    let sql = format!(
        "INSERT INTO {table} ({}) VALUES ({marks})",
        names.join(", ")
    );
    let cells = row.values().map(|value| match value {
        Value::Null => Cell::Null,
        Value::Number(number) => Cell::Integer(number.as_i64().unwrap()),
        Value::String(text) => Cell::Text(text.clone()),
        other => Cell::Text(other.to_string()),
    });
    db.execute(&sql, params_from_iter(cells)).unwrap();
}

pub fn load(db: &Connection) {
    // The rows the triggers would write are among the recorded ones.
    let triggers: Vec<(String, String)> = db
        .prepare("SELECT name, sql FROM sqlite_schema WHERE type = 'trigger'")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (name, _) in &triggers {
        db.execute_batch(&format!("DROP TRIGGER {name}")).unwrap();
    }
    let tables: Value = serde_json::from_str(include_str!("../fixtures/busy.json")).unwrap();
    for (table, recorded) in tables.as_object().unwrap() {
        db.execute(&format!("DELETE FROM {table}"), []).unwrap();
        let columns = recorded["columns"].as_array().unwrap();
        for row in recorded["rows"].as_array().unwrap() {
            let cells = columns.iter().zip(row.as_array().unwrap());
            let row = cells.map(|(name, cell)| (name.as_str().unwrap().to_owned(), cell.clone()));
            insert(db, table, &Value::Object(row.collect()));
        }
    }
    for (_, sql) in &triggers {
        db.execute_batch(sql).unwrap();
    }
}
