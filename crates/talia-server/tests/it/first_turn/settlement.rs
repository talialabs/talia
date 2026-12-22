//! A thread that nobody came back to settles by itself, and the next message
//! brings it back.

use std::time::Duration;

use serde_json::json;
use talia_contracts_rpc::ProjectsMutateRpc;
use talia_store::rusqlite::{Connection, OpenFlags};

use super::worktree::{git, make_repository};
use super::{LONGEST_WAIT, PROJECT, Steps, Stored, THREAD, Watch, use_fake_claude};
use crate::client::Client;
use crate::server::{Home, Server};

/// Moves every time the server stored a year back.
fn age(home: &Home) {
    let database = Connection::open(home.state_dir().join("statev2.sqlite")).expect("a database");
    let year: i32 = database
        .query_row(
            "SELECT substr(created_at, 1, 4) FROM orchestration_v2_projection_threads",
            [],
            |row| row.get::<_, String>(0),
        )
        .expect("a thread")
        .parse()
        .expect("a year");
    let columns: Vec<(String, String)> = database
        .prepare(
            "SELECT t.name, c.name FROM sqlite_schema t, pragma_table_info(t.name) c \
             WHERE t.type = 'table' AND t.name LIKE 'orchestration_v2_projection_%' \
             AND c.type = 'TEXT'",
        )
        .expect("the columns")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("the columns")
        .map(|row| row.expect("a column"))
        .collect();
    let (now, then) = (format!("{year}-"), format!("{}-", year - 1));
    for (table, column) in columns {
        let update = format!("UPDATE {table} SET {column} = replace({column}, ?1, ?2)");
        database.execute(&update, [&now, &then]).expect(&update);
    }
}

fn settled(home: &Home) -> bool {
    let stored = Stored::read(home);
    stored
        .events
        .iter()
        .any(|(kind, _)| kind == "thread.settled")
}

#[tokio::test]
async fn a_quiet_thread_settles_by_itself_and_a_message_brings_it_back() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = path.send("first", "Say hello").await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "completed");
    drop(watch);
    assert!(!settled(&home), "{}", path.trouble());
    drop(path);
    server.stop().await;
    age(&home);

    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let wait = async {
        while !settled(&home) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(LONGEST_WAIT, wait).await;
    assert!(waited.is_ok(), "{}", path.trouble());
    let stored = Stored::read(&home);
    assert_eq!(stored.refused, [], "{}", path.trouble());

    let mut watch = Watch::open(&home, &mut path.client).await;
    let run = path.send("again", "Say hello").await;
    assert_eq!(watch.ended(&mut path.client, &run).await, "completed");
    let stored = Stored::read(&home);
    let thread = stored
        .events
        .iter()
        .rev()
        .find(|(_, payload)| payload["id"] == THREAD)
        .map(|(_, payload)| payload.clone())
        .expect("the thread");
    assert_eq!(thread["settledOverride"], json!(null), "{}", path.trouble());
    assert_eq!(thread["settledAt"], json!(null), "{}", path.trouble());
}

/// Settlements whose script has not been dealt with.
fn waiting_scripts(home: &Home) -> Vec<String> {
    let database = Connection::open_with_flags(
        home.state_dir().join("statev2.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .expect("the database");
    let mut statement = database
        .prepare("SELECT thread_id FROM pending_settle_scripts")
        .expect("the queue");
    let rows = statement
        .query_map([], |row| row.get(0))
        .expect("the queue");
    rows.map(|row| row.expect("a thread")).collect()
}

async fn until(path: &Steps<'_>, what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let waited = tokio::time::timeout(LONGEST_WAIT, wait).await;
    assert!(waited.is_ok(), "no {what}:\n{}", path.trouble());
}

#[tokio::test]
async fn settling_runs_the_settle_script_but_not_in_a_folder_another_server_uses() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let project = home.project();
    let worktree = |name: &str| {
        let folder = home.path().join(name);
        let path = folder.display().to_string();
        git(&project, &["worktree", "add", "-q", "-b", name, &path]);
        folder
    };
    let (theirs, mine) = (worktree("theirs"), worktree("mine"));
    // As after an import that found a thread working in the first one.
    let imported = json!({
        "source": home.path().join("elsewhere"), "importedAt": "2026-01-01T00:00:00.000Z",
        "threads": [], "nativeSessions": [], "folders": [theirs],
    });
    std::fs::write(
        home.state_dir().join("imported.json"),
        talia_json::stringify(&imported),
    )
    .expect("the file");
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let created = path
        .client
        .call::<ProjectsMutateRpc>(json!({
            "type": "project.create", "commandId": "command-project",
            "projectId": PROJECT, "title": "A project",
            "workspaceRoot": project.display().to_string(),
            "scripts": [{
                "id": "teardown", "name": "Teardown", "icon": "test",
                "command": "echo \"$T3CODE_WORKTREE_PATH\" >> \"$T3CODE_PROJECT_ROOT/settled.log\"",
                "runOnWorktreeCreate": false, "runOnSettle": true,
            }],
        }))
        .await;
    assert!(created.is_some(), "{}", path.client.report);

    for (name, folder) in [("theirs", &theirs), ("mine", &mine)] {
        path.dispatch(json!({
            "type": "thread.create", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command-{name}"), "threadId": name, "projectId": PROJECT,
            "title": name,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": name, "worktreePath": folder,
        }))
        .await;
        path.dispatch(json!({
            "type": "thread.settle", "commandId": format!("settle-{name}"), "threadId": name,
        }))
        .await;
        until(&path, "the end of the settlement's script", || {
            settled(&home) && waiting_scripts(&home).is_empty()
        })
        .await;
    }
    let log = project.join("settled.log");
    until(&path, "a line of the script", || log.exists()).await;
    let lines = std::fs::read_to_string(&log).expect("the log");
    assert_eq!(
        lines.trim(),
        mine.display().to_string(),
        "{}",
        path.trouble()
    );
}
