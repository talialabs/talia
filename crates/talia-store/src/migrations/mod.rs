//! Upstream's migrations, its ledger and its rules for which histories may be
//! continued.

pub(crate) mod ahead;
mod data;
mod manifest;
mod repairs;

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::error::{Error, Result};

/// The newest migration this build knows.
pub const HEAD: u32 = manifest::MIGRATIONS[manifest::MIGRATIONS.len() - 1].id;

const FIRST_V2: u32 = 55;

/// Between the statements of one migration's file.
const SEPARATOR: &str = "\n--;;\n";

struct Migration {
    id: u32,
    name: &'static str,
    /// Whether it scans or rewrites every turn item, event or message.
    long: bool,
    sql: &'static str,
}

impl Migration {
    fn statements(&self) -> impl Iterator<Item = &'static str> {
        self.sql
            .split(SEPARATOR)
            .filter(|statement| !statement.is_empty())
    }
}

/// One step of an upgrade, for a progress display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MigrationProgress {
    pub current: usize,
    pub total: usize,
    pub long: bool,
    pub id: u32,
    pub name: &'static str,
}

/// A migration this run applied.
pub type Applied = (u32, &'static str);

/// Every migration's id and name, in order.
pub fn manifest() -> impl Iterator<Item = (u32, &'static str)> {
    manifest::MIGRATIONS
        .iter()
        .map(|migration| (migration.id, migration.name))
}

fn name_of(id: u32) -> Option<&'static str> {
    manifest::MIGRATIONS
        .iter()
        .find(|migration| migration.id == id)
        .map(|migration| migration.name)
}

pub(crate) fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.prepare_cached("SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1")?
        .exists([name])
}

pub(crate) fn column_exists(
    conn: &Connection,
    table: &str,
    column: &str,
) -> rusqlite::Result<bool> {
    conn.prepare_cached("SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2")?
        .exists([table, column])
}

fn recorded(conn: &Connection) -> rusqlite::Result<BTreeMap<u32, String>> {
    if !table_exists(conn, "effect_sql_migrations")? {
        return Ok(BTreeMap::new());
    }
    conn.prepare("SELECT migration_id, name FROM effect_sql_migrations")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect()
}

/// The id under which a preview of V2 recorded itself, when the database
/// comes from one.
enum Preview {
    No,
    At(u32),
    Invalid,
}

fn preview_of(history: &BTreeMap<u32, String>) -> Preview {
    let legacy = [53, 54].into_iter().find(|id| {
        history
            .get(id)
            .is_some_and(|name| name == "OrchestrationV2")
    });
    let Some(legacy) = legacy else {
        return Preview::No;
    };
    let valid = history.range(53..).all(|(&id, name)| {
        id == legacy
            || (legacy == 54
                && ((id == 53 && name == "PullRequestFilesViewed")
                    || (id == 55 && name == "RemoveRedundantProjectionIndexes")))
    });
    if valid {
        Preview::At(legacy)
    } else {
        Preview::Invalid
    }
}

/// Where a database stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct History {
    /// The newest migration applied, 0 for a new database.
    pub latest: u32,
    /// Whether the ledger is a V2 preview's and must be renumbered first.
    preview: bool,
}

/// Reads the ledger and refuses a history this build cannot continue. It
/// writes nothing.
pub fn check(conn: &Connection) -> Result<History> {
    check_through(conn, HEAD)
}

fn check_through(conn: &Connection, through: u32) -> Result<History> {
    let mut history = recorded(conn)?;
    if let Some((&id, name)) = history
        .range(FIRST_V2..)
        .rev()
        .find(|(id, _)| name_of(**id).is_none())
    {
        return Err(Error::Migration(format!(
            "This talia build does not support database migration {id}_{name}. Its latest \
             migration is {HEAD}. Start the build that wrote the database or update to a release \
             that includes this migration."
        )));
    }

    let mut preview = false;
    if through >= FIRST_V2 {
        match preview_of(&history) {
            Preview::No => {}
            Preview::Invalid => {
                return Err(Error::Migration(
                    "Cannot upgrade V2 preview with unexpected later migrations. Start the build \
                     that wrote this database."
                        .to_owned(),
                ));
            }
            Preview::At(_) => {
                preview = true;
                let indexes_removed = history.contains_key(&55);
                history.retain(|&id, _| id < 53);
                for id in 53..=55 {
                    history.insert(id, name_of(id).unwrap_or_default().to_owned());
                }
                if indexes_removed {
                    history.insert(56, "RemoveRedundantProjectionIndexes".to_owned());
                }
            }
        }
    }

    let latest = history.keys().next_back().copied().unwrap_or(0);
    for migration in &manifest::MIGRATIONS {
        let Migration { id, name, .. } = *migration;
        if id < FIRST_V2 || id > latest || id > through {
            continue;
        }
        let actual = history.get(&id).map(String::as_str);
        if actual != Some(name) {
            let actual = actual.unwrap_or("nothing");
            return Err(Error::Migration(format!(
                "This database's migration history would skip {id}_{name} (recorded: {actual}). \
                 Start the build that wrote it, or report this migration history so an upgrade \
                 path can be added."
            )));
        }
    }

    let divergent: Vec<String> = history
        .iter()
        .filter(|(id, name)| name_of(**id) != Some(name.as_str()))
        .map(|(id, name)| {
            format!(
                "{id}:{name} (this build: {})",
                name_of(*id).unwrap_or("unknown")
            )
        })
        .collect();
    if !divergent.is_empty() {
        tracing::warn!(
            ?divergent,
            "Database migration history diverges from this build; recorded migration ids are \
             skipped, not reconciled by name."
        );
    }
    Ok(History { latest, preview })
}

/// An empty database in memory at the newest migration: what the schema of a
/// database that this build continues looks like.
pub fn empty_at_head() -> Result<Connection> {
    let mut conn = Connection::open_in_memory()?;
    run(&mut conn, HEAD, &mut |_| {})?;
    ahead::run(&mut conn, &mut |_| {})?;
    Ok(conn)
}

/// Runs what is pending up to `through`, each migration in its own
/// transaction so that a restart resumes after the last finished one.
pub(crate) fn run(
    conn: &mut Connection,
    through: u32,
    progress: &mut dyn FnMut(MigrationProgress),
) -> Result<Vec<Applied>> {
    let History { latest, preview } = check_through(conn, through)?;
    if preview || latest < through {
        tracing::info!("Running database migrations");
    }
    let mut applied = if preview {
        reconcile_preview(conn)?
    } else {
        Vec::new()
    };
    let pending: Vec<&Migration> = manifest::MIGRATIONS
        .iter()
        .filter(|migration| migration.id > latest && migration.id <= through)
        .collect();
    for (index, migration) in pending.iter().enumerate() {
        let step = MigrationProgress {
            current: index + 1,
            total: pending.len(),
            long: migration.long,
            id: migration.id,
            name: migration.name,
        };
        progress(step);
        if latest > 0 {
            let suffix = if step.long { ", long step" } else { "" };
            tracing::info!(
                migration = format!("{}_{}", migration.id, migration.name),
                "Upgrading database ({} of {}{suffix})",
                step.current,
                step.total,
            );
        }
        if apply(conn, migration)? {
            applied.push((migration.id, migration.name));
        }
    }
    if !applied.is_empty() {
        tracing::info!("Migrations ran successfully");
    }
    Ok(applied)
}

fn apply(conn: &mut Connection, migration: &Migration) -> Result<bool> {
    conn.execute_batch(manifest::LEDGER)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let latest: Option<u32> = tx
        .query_row(
            "SELECT migration_id FROM effect_sql_migrations ORDER BY migration_id DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if latest.is_some_and(|latest| latest >= migration.id) {
        return Ok(false);
    }
    record(&tx, migration.id, migration.name)?;
    execute(&tx, migration).map_err(|error| {
        Error::Migration(format!(
            "Migration \"{}_{}\" failed: {error}",
            migration.id, migration.name
        ))
    })?;
    tx.commit()?;
    Ok(true)
}

fn record(tx: &Transaction, id: u32, name: &str) -> rusqlite::Result<()> {
    tx.execute(
        r#"INSERT INTO "effect_sql_migrations" ("migration_id","name") VALUES (?,?)"#,
        params![id, name],
    )?;
    Ok(())
}

fn execute(tx: &Transaction, migration: &Migration) -> Result<()> {
    let id = migration.id;
    // These two only repair the message search index, where there is one.
    let no_index = matches!(id, 74 | 130) && !table_exists(tx, "orchestration_v2_message_search")?;
    if !no_index {
        for statement in migration.statements() {
            // A history that diverged before V2 may hold the column already.
            if let Some((table, column)) = added_column(statement)
                && column_exists(tx, table, column)?
            {
                continue;
            }
            // Between the new event columns and the receipts copied over them,
            // upstream writes a baseline event for every project.
            if id == 55
                && statement
                    .trim_start()
                    .starts_with("INSERT INTO orchestration_command_receipts")
            {
                data::project_baseline(tx)?;
            }
            tx.execute_batch(statement)?;
        }
    }
    match id {
        50 => repairs::link_legacy_pull_requests(tx),
        64 => repairs::canonicalize_pull_request_links(tx),
        66 => repairs::repair_client_settlements(tx),
        81 => data::backfill_search_text(tx),
        133 => data::strip_image_bytes(tx),
        134 => data::refresh_link_search_text(tx),
        163 => data::backfill_cjk_pairs(tx),
        _ => Ok(()),
    }
}

/// The table and column of an `ALTER TABLE … ADD COLUMN …`.
fn added_column(statement: &str) -> Option<(&str, &str)> {
    let mut words = statement.split_whitespace();
    let (alter, table_word, table) = (words.next()?, words.next()?, words.next()?);
    let (add, column_word, column) = (words.next()?, words.next()?, words.next()?);
    [alter, table_word, add, column_word]
        .iter()
        .zip(["ALTER", "TABLE", "ADD", "COLUMN"])
        .all(|(word, expected)| word.eq_ignore_ascii_case(expected))
        .then_some((table, column))
}

/// Previews used V2 ids 53 and 54; their schema and import progress are kept
/// while the ids move to where this build expects them.
fn reconcile_preview(conn: &mut Connection) -> Result<Vec<Applied>> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let preview = match preview_of(&recorded(&tx)?) {
        Preview::No => return Ok(Vec::new()),
        Preview::Invalid => {
            return Err(Error::Migration(
                "Cannot upgrade V2 preview with unexpected later migrations.".to_owned(),
            ));
        }
        Preview::At(id) => id,
    };
    let mut applied = Vec::new();
    let missing: &[u32] = if preview == 53 { &[53, 54] } else { &[54] };
    for migration in &manifest::MIGRATIONS {
        if missing.contains(&migration.id) {
            execute(&tx, migration)?;
            applied.push((migration.id, migration.name));
        }
    }
    // Move the later entry first to avoid a primary-key collision.
    tx.execute(
        "UPDATE effect_sql_migrations SET migration_id = 56 \
         WHERE migration_id = 55 AND name = 'RemoveRedundantProjectionIndexes'",
        [],
    )?;
    tx.execute(
        "UPDATE effect_sql_migrations SET migration_id = 55 \
         WHERE migration_id = ?1 AND name = 'OrchestrationV2'",
        [preview],
    )?;
    for &id in missing {
        tx.execute(
            "INSERT INTO effect_sql_migrations (migration_id, name) VALUES (?1, ?2)",
            params![id, name_of(id)],
        )?;
    }
    tx.commit()?;
    Ok(applied)
}
