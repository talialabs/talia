//! The cleanup on a copy of a database and a repository that upstream's server
//! wrote, against what its own cleanup left of them.

use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::Path;

use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::json;
use talia_store::rusqlite::Connection;

use crate::fixture::Server;
use crate::snapshots::Log;

const DATABASE: &[u8] = include_bytes!("../upstream/expected/recorded.sqlite.gz");
const REPOSITORY: &[u8] = include_bytes!("../upstream/expected/recorded.bundle");
const RECORDED: &str = include_str!("../upstream/expected/recorded.json");

#[derive(Deserialize)]
struct Recorded {
    before: Left,
    after: Left,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
struct Left {
    refs: BTreeSet<String>,
    scopes: BTreeSet<String>,
    checkpoints: BTreeSet<String>,
}

/// Writes the recorded database for the folders of this test.
fn put_back(state: &Path) -> Result<()> {
    let mut database = Vec::new();
    flate2::read::GzDecoder::new(DATABASE).read_to_end(&mut database)?;
    let file = state.join("statev2.sqlite");
    std::fs::write(&file, database)?;
    let base = state.parent().unwrap_or(state);
    let top = base.parent().unwrap_or(base);
    let folders = [
        ("$PROJECT", top.join("root/project")),
        ("$BASE", base.to_owned()),
        ("$HOME", top.join("home")),
    ];
    let conn = Connection::open(file)?;
    let columns = "SELECT t.name, c.name FROM sqlite_schema t, pragma_table_info(t.name) c
        WHERE t.type = 'table' AND (t.name LIKE 'projection_%' OR t.name LIKE 'orchestration_%')
          AND t.name NOT LIKE '%_search%'";
    let columns = conn
        .prepare(columns)?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<(String, String)>, _>>()?;
    for (table, column) in columns {
        for (known, folder) in &folders {
            let folder = folder.to_string_lossy();
            conn.execute(
                &format!(
                    "UPDATE \"{table}\" SET \"{column}\" = replace(\"{column}\", ?1, ?2)
                     WHERE typeof(\"{column}\") = 'text' AND instr(\"{column}\", ?1)"
                ),
                [*known, &*folder],
            )?;
        }
    }
    Ok(())
}

/// The server's database, and the repository with the worktrees that it names.
async fn recorded(dry_run: bool) -> Result<Server> {
    let server = Server::over(json!({}), dry_run, put_back).await?;
    std::fs::write(server.root.join("bundle"), REPOSITORY)?;
    server.sh("git init -q project; cd project
        git fetch -q --update-head-ok ../bundle '+refs/*:refs/*'; git reset -q --hard main")?;
    let worktrees = strings(
        &server,
        "SELECT json_extract(payload_json, '$.branch') || ' ' || json_extract(payload_json, '$.worktreePath')
         FROM orchestration_v2_projection_threads
         WHERE json_extract(payload_json, '$.worktreePath') IS NOT NULL",
    )
    .await?;
    ensure!(worktrees.len() == 2, "{worktrees:?}");
    for worktree in worktrees {
        let (branch, path) = worktree.split_once(' ').unwrap_or_default();
        server.sh(&format!("cd project; git worktree add -q {path} {branch}"))?;
    }
    Ok(server)
}

async fn strings(server: &Server, sql: &'static str) -> Result<BTreeSet<String>> {
    let read = server.store.read(move |conn| {
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok::<_, talia_store::Error>(rows.collect::<Result<_, _>>()?)
    });
    Ok(read.await?)
}

async fn left(server: &Server) -> Result<Left> {
    server.sh("git -C project for-each-ref '--format=%(refname)' refs/t3 > refs")?;
    let refs = std::fs::read_to_string(server.root.join("refs"))?;
    let scopes = "SELECT scope_id FROM orchestration_v2_projection_checkpoint_scopes";
    let checkpoints = "SELECT checkpoint_id FROM orchestration_v2_projection_checkpoints";
    Ok(Left {
        refs: refs.lines().map(str::to_owned).collect(),
        scopes: strings(server, scopes).await?,
        checkpoints: strings(server, checkpoints).await?,
    })
}

/// The number behind `name=` in the lines that say `what`, added up.
fn counted(log: &str, what: &str, name: &str) -> usize {
    let name = format!(" {name}=");
    log.lines()
        .filter(|line| line.contains(what))
        .filter_map(|line| {
            line.split_once(&name)?
                .1
                .split(' ')
                .next()?
                .parse::<usize>()
                .ok()
        })
        .sum()
}

/// First the dry run and its count, then the real one: what goes is what was
/// counted, what upstream's cleanup deleted of the same data, and no more.
#[tokio::test]
async fn a_recorded_server_is_cleaned_up_as_upstream_does() -> Result<()> {
    let recorded_data: Recorded = serde_json::from_str(RECORDED)?;
    let (before, after) = (recorded_data.before, recorded_data.after);
    let refs = before.refs.len() - after.refs.len();
    let scopes = before.scopes.len() - after.scopes.len();
    ensure!(refs > 0 && scopes > 0 && !after.refs.is_empty());

    let log = Log::default();
    let _logs = log.listen();
    let why = "their thread was deleted";
    let server = recorded(true).await?;
    assert_eq!(left(&server).await?, before);
    server.run().await?;
    let said = log.take();
    assert_eq!(counted(&said, why, "refs"), refs, "{said}");
    assert_eq!(counted(&said, why, "scopes"), scopes, "{said}");
    for name in &before.refs {
        assert_eq!(said.contains(name), !after.refs.contains(name), "{name}");
    }
    assert_eq!(left(&server).await?, before);

    let server = recorded(false).await?;
    server.run().await?;
    let said = log.take();
    let done = "removed undo snapshots of deleted threads";
    assert_eq!(counted(&said, done, "refs"), refs, "{said}");
    assert_eq!(counted(&said, done, "scopes"), scopes, "{said}");
    assert_eq!(left(&server).await?, after);

    // Every snapshot that a thread can still go back to is there, with its files.
    let kept = strings(
        &server,
        "SELECT json_extract(c.payload_json, '$.ref')
         FROM orchestration_v2_projection_checkpoints c
         JOIN orchestration_v2_projection_threads t USING (thread_id)
         WHERE c.status = 'ready' AND (t.deleted_at IS NULL OR t.thread_id IN (
           SELECT json_extract(payload_json, '$.forkedFrom.threadId')
           FROM orchestration_v2_projection_threads WHERE deleted_at IS NULL))",
    )
    .await?;
    ensure!(kept.len() == after.checkpoints.len(), "{kept:?}");
    for name in kept {
        server.sh(&format!(
            "git -C project ls-tree -r {name} | grep -q README.md"
        ))?;
    }

    // Nothing is left for the next one.
    server.run().await?;
    assert_eq!(left(&server).await?, after);
    assert!(!log.take().contains("undo snapshots"));
    Ok(())
}
