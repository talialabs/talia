//! A database as text, as upstream/dump.mjs writes it.

use serde_json::{Map, Value, json};
use talia_store::rusqlite::{Connection, Row, types::ValueRef};
use talia_store::{Error, Store};

const SEARCH: [&str; 2] = [
    "orchestration_v2_message_search",
    "orchestration_v2_message_cjk_search",
];

fn text(row: &Row, column: usize) -> Option<String> {
    match row.get_ref(column).unwrap() {
        ValueRef::Text(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        ValueRef::Integer(number) => Some(number.to_string()),
        ValueRef::Null => None,
        other => panic!("unexpected {other:?}"),
    }
}

fn rows<T>(conn: &Connection, sql: &str, read: impl Fn(&Row) -> T) -> Vec<T> {
    let mut statement = conn.prepare(sql).unwrap();
    let rows = statement.query_map([], |row| Ok(read(row))).unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn take(conn: &Connection) -> Value {
    let schema = rows(
        conn,
        "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY rowid",
        |row| {
            json!([
                text(row, 0),
                text(row, 1),
                text(row, 2),
                text(row, 3)
            ])
        },
    );

    let mut names: Vec<String> = schema
        .iter()
        .filter(|object| {
            object[0] == "table"
                && !object[3]
                    .as_str()
                    .is_some_and(|sql| sql.starts_with("CREATE VIRTUAL"))
        })
        .map(|object| object[1].as_str().unwrap().to_owned())
        .filter(|table| table != "effect_sql_migrations")
        .filter(|table| {
            !SEARCH
                .iter()
                .any(|index| table.starts_with(&format!("{index}_")))
        })
        .collect();
    names.sort();

    let mut tables = Map::new();
    for table in names {
        let columns: Vec<String> = rows(
            conn,
            &format!("SELECT name FROM pragma_table_info('{table}')"),
            |row| row.get(0).unwrap(),
        );
        let select = |first: Option<&str>| {
            let selected: Vec<String> = first
                .into_iter()
                .chain(columns.iter().map(String::as_str))
                .map(|column| format!("quote({})", quoted(column)))
                .collect();
            format!("SELECT {} FROM {}", selected.join(", "), quoted(&table))
        };
        let with_rowid = format!("{} ORDER BY rowid", select(Some("rowid")));
        let sql = if conn.prepare(&with_rowid).is_ok() {
            with_rowid
        } else {
            select(None)
        };
        let mut lines = rows(conn, &sql, |row| {
            (0..row.as_ref().column_count())
                .map(|column| text(row, column).unwrap())
                .collect::<Vec<_>>()
                .join("|")
        });
        // Written from the clock when the table is made.
        if table == "orchestration_v2_projection_metadata" {
            for line in &mut lines {
                *line = without_clock(line);
            }
        }
        if !lines.is_empty() {
            tables.insert(table, json!(lines));
        }
    }

    let exists = |table: &str| schema.iter().any(|object| object[1] == table);
    let ledger = if exists("effect_sql_migrations") {
        rows(
            conn,
            "SELECT migration_id || ' ' || name FROM effect_sql_migrations ORDER BY migration_id",
            |row| text(row, 0),
        )
    } else {
        Vec::new()
    };

    let mut search = Map::new();
    for index in SEARCH {
        if !exists(index) {
            continue;
        }
        conn.execute_batch(&format!(
            "CREATE VIRTUAL TABLE temp.vocabulary USING fts5vocab(main, {index}, instance)"
        ))
        .unwrap();
        let words = rows(
            conn,
            "SELECT quote(term) || ' ' || doc || ' ' || \"offset\" FROM temp.vocabulary \
             ORDER BY term, doc, \"offset\"",
            |row| text(row, 0),
        );
        conn.execute_batch("DROP TABLE temp.vocabulary").unwrap();
        if !words.is_empty() {
            search.insert(index.to_owned(), json!(words));
        }
    }
    json!({ "schema": schema, "tables": tables, "ledger": ledger, "search": search })
}

/// Replaces the first quoted ISO timestamp with `'now'`.
fn without_clock(line: &str) -> String {
    let found = line.match_indices('\'').find(|(at, _)| {
        line.get(at + 1..at + 26).is_some_and(|rest| {
            rest.ends_with("Z'") && rest.as_bytes()[4] == b'-' && rest.as_bytes()[10] == b'T'
        })
    });
    match found {
        Some((at, _)) => format!("{}'now'{}", &line[..at], &line[at + 26..]),
        None => line.to_owned(),
    }
}

pub(crate) async fn dump(store: &Store) -> Value {
    store
        .exclusive(|conn| -> Result<Value, Error> { Ok(take(conn)) })
        .await
        .unwrap()
}
