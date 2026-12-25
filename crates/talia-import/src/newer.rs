//! A database of a newer app than this talia follows. Its newest migrations
//! mostly add: an index, a column, a table. So the copy is brought back to the
//! schema talia knows, and what only the newer app has is left out and named. A
//! table or column of ours that is gone or of another kind refuses the import:
//! nothing is guessed.
//!
//! What a record says is not looked at here: one that talia cannot read is
//! found when the threads are read ([`crate::unreadable`]).

use std::collections::{BTreeMap, BTreeSet};

use talia_store::rusqlite::{Connection, Error as Sqlite, params};
use talia_store::{HEAD, empty_at_head};

/// What the copy of a newer database does without.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Newer {
    /// The migration of the source.
    pub migration: u32,
    /// Tables and columns (`table.column`) that held something.
    pub left_out: Vec<String>,
}

/// Why a newer database cannot be used.
#[derive(Debug, thiserror::Error)]
pub(crate) enum Unfit {
    /// What is missing or of another kind.
    #[error("{0}")]
    Changed(String),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
}

impl From<Sqlite> for Unfit {
    fn from(error: Sqlite) -> Self {
        Self::Store(error.into())
    }
}

type Result<T> = std::result::Result<T, Unfit>;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Column {
    name: String,
    kind: String,
    /// 0 for one that holds what is written to it, else how SQLite makes it.
    hidden: i64,
}

/// A statement as it was written. Two that differ only in their spaces are the same.
#[derive(Clone, Debug)]
struct Sql(String);

impl PartialEq for Sql {
    fn eq(&self, other: &Self) -> bool {
        self.0.split_whitespace().eq(other.0.split_whitespace())
    }
}

impl Eq for Sql {}

#[derive(Debug, PartialEq, Eq)]
struct Table {
    sql: Sql,
    columns: Vec<Column>,
    has_rowid: bool,
}

impl Table {
    fn is_virtual(&self) -> bool {
        self.sql.0.starts_with("CREATE VIRTUAL TABLE")
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Schema {
    tables: BTreeMap<String, Table>,
    /// Indexes, triggers and views: kind and statement by name.
    others: BTreeMap<String, (String, Sql)>,
}

/// Made by SQLite, or by upstream's workflow engine outside its migrations.
fn is_foreign(table: &str) -> bool {
    table.starts_with("sqlite_") || table.starts_with("cluster_")
}

/// A name in a statement.
fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn columns(conn: &Connection, table: &str) -> Result<Vec<Column>> {
    let mut statement =
        conn.prepare("SELECT name, upper(type), hidden FROM pragma_table_xinfo(?1) ORDER BY cid")?;
    let found = statement.query_map([table], |row| {
        Ok(Column {
            name: row.get(0)?,
            kind: row.get(1)?,
            hidden: row.get(2)?,
        })
    })?;
    Ok(found.collect::<std::result::Result<_, _>>()?)
}

impl Schema {
    fn of(conn: &Connection) -> Result<Self> {
        let mut schema = Self {
            tables: BTreeMap::new(),
            others: BTreeMap::new(),
        };
        // `shadow`: what a virtual table keeps its own data in.
        let mut statement = conn.prepare(
            "SELECT kept.type, kept.name, kept.sql, COALESCE(list.type, ''), COALESCE(list.wr, 0)
             FROM sqlite_schema AS kept
             LEFT JOIN pragma_table_list AS list
               ON list.schema = 'main' AND list.name = kept.name AND kept.type = 'table'
             WHERE kept.sql IS NOT NULL",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let (kind, name): (String, String) = (row.get(0)?, row.get(1)?);
            let sql = Sql(row.get(2)?);
            if kind != "table" {
                schema.others.insert(name, (kind, sql));
                continue;
            }
            if is_foreign(&name) || row.get::<_, String>(3)? == "shadow" {
                continue;
            }
            let columns = columns(conn, &name)?;
            let has_rowid = !row.get::<_, bool>(4)?;
            let table = Table {
                sql,
                columns,
                has_rowid,
            };
            schema.tables.insert(name, table);
        }
        // What belongs to a table that is not looked at is not looked at either.
        let mut foreign = conn.prepare(
            "SELECT name, tbl_name FROM sqlite_schema WHERE type != 'table' AND sql IS NOT NULL",
        )?;
        let mut rows = foreign.query([])?;
        while let Some(row) = rows.next()? {
            if is_foreign(&row.get::<_, String>(1)?) {
                schema.others.remove(&row.get::<_, String>(0)?);
            }
        }
        Ok(schema)
    }

    /// What `self`, the newer one, lacks of what talia reads and writes.
    fn refuse_what_changed(&self, known: &Self) -> Result<()> {
        for (name, table) in &known.tables {
            let Some(found) = self.tables.get(name) else {
                return Err(Unfit::Changed(format!("the table {name} is gone")));
            };
            if table.is_virtual() && found.sql != table.sql {
                return Err(Unfit::Changed(format!("the table {name} is another one")));
            }
            for column in &table.columns {
                let same = found.columns.iter().find(|same| same.name == column.name);
                match same {
                    None => {
                        let gone = format!("the column {name}.{} is gone", column.name);
                        return Err(Unfit::Changed(gone));
                    }
                    Some(same) if same != column => {
                        let other = format!("the column {name}.{} is another one", column.name);
                        return Err(Unfit::Changed(other));
                    }
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }
}

/// Refuses a newer database that [`fit`] could not use. It writes nothing.
pub(crate) fn check(conn: &Connection) -> Result<()> {
    Schema::of(conn)?.refuse_what_changed(&Schema::of(&empty_at_head()?)?)
}

/// Whether any row has something in `column`.
fn holds(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let (table, column) = (quoted(table), quoted(column));
    let sql = format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE {column} IS NOT NULL)");
    Ok(conn.query_row(&sql, [], |row| row.get(0))?)
}

/// Writes a table anew as talia knows it, with the rows it has.
fn rebuild(conn: &Connection, name: &str, known: &Table) -> Result<()> {
    let sequence: Option<i64> = conn
        .prepare("SELECT seq FROM sqlite_sequence WHERE name = ?1")?
        .query_map([name], |row| row.get(0))?
        .next()
        .transpose()?;
    let old = quoted(&format!("newer_{name}"));
    conn.execute_batch(&format!("ALTER TABLE {} RENAME TO {old};", quoted(name)))?;
    conn.execute_batch(&known.sql.0)?;
    // The search indexes name messages by their row number.
    let has_key = known.columns.iter().any(|column| column.name == "rowid");
    let mut kept: Vec<String> = Vec::new();
    if known.has_rowid && !has_key {
        kept.push("rowid".to_owned());
    }
    let stored = known.columns.iter().filter(|column| column.hidden == 0);
    kept.extend(stored.map(|column| quoted(&column.name)));
    let kept = kept.join(", ");
    conn.execute_batch(&format!(
        "INSERT INTO {} ({kept}) SELECT {kept} FROM {old}; DROP TABLE {old};",
        quoted(name)
    ))?;
    if let Some(sequence) = sequence {
        conn.execute(
            "UPDATE sqlite_sequence SET seq = MAX(seq, ?2) WHERE name = ?1",
            params![name, sequence],
        )?;
    }
    Ok(())
}

/// Brings a copy of a newer database back to what talia knows, in one step.
pub(crate) fn fit(conn: &mut Connection) -> Result<Newer> {
    let reference = empty_at_head()?;
    let known = Schema::of(&reference)?;
    conn.pragma_update(None, "foreign_keys", false)?;
    // A table that is renamed must not take the statements of others along.
    conn.pragma_update(None, "legacy_alter_table", true)?;
    let tx = conn.transaction()?;
    let migration = tx.query_row(
        "SELECT MAX(migration_id) FROM effect_sql_migrations",
        [],
        |row| row.get(0),
    )?;
    let mut newer = Newer {
        migration,
        left_out: Vec::new(),
    };
    let found = Schema::of(&tx)?;
    found.refuse_what_changed(&known)?;

    // Triggers first, all of them: they would run while a table is written anew.
    for (name, (kind, sql)) in &found.others {
        let is_ours = known.others.get(name).is_some_and(|(_, ours)| ours == sql);
        if kind == "trigger" || !is_ours {
            tx.execute_batch(&format!("DROP {kind} {};", quoted(name)))?;
        }
    }
    for (name, table) in &found.tables {
        let Some(ours) = known.tables.get(name) else {
            let sql = format!("SELECT EXISTS (SELECT 1 FROM {})", quoted(name));
            if tx.query_row(&sql, [], |row| row.get(0))? {
                newer.left_out.push(name.clone());
            }
            tx.execute_batch(&format!("DROP TABLE {};", quoted(name)))?;
            continue;
        };
        if table.sql == ours.sql {
            continue;
        }
        let names: BTreeSet<&str> = { ours.columns.iter() }
            .map(|column| column.name.as_str())
            .collect();
        for column in &table.columns {
            if !names.contains(column.name.as_str()) && holds(&tx, name, &column.name)? {
                newer.left_out.push(format!("{name}.{}", column.name));
            }
        }
        rebuild(&tx, name, ours)?;
    }
    let left = Schema::of(&tx)?;
    for (name, (_, sql)) in &known.others {
        if !left.others.contains_key(name) {
            tx.execute_batch(&sql.0)?;
        }
    }
    // The newest keep the time a thread moved last only in its column.
    tx.execute(
        "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_set(payload_json, '$.updatedAt', updated_at)
         WHERE CASE WHEN json_valid(payload_json)
           THEN payload_json ->> '$.updatedAt' < updated_at ELSE 0 END",
        [],
    )?;
    tx.execute(
        "DELETE FROM effect_sql_migrations WHERE migration_id > ?1",
        [HEAD],
    )?;
    if Schema::of(&tx)? != known {
        return Err(Unfit::Changed(
            "its tables cannot be brought back".to_owned(),
        ));
    }
    talia_store::check(&tx)?;
    tx.commit()?;
    conn.pragma_update(None, "legacy_alter_table", false)?;
    Ok(newer)
}
