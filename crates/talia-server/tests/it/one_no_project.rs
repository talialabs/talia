//! A home that was imported before the import gave "No project" the folder of
//! its new server has two of them. The next start leaves one.

use std::path::Path;

use serde_json::{Value, json};
use talia_contracts_rpc::{
    OrchestrationDispatchCommandRpc, ProjectsEnsureScratchRpc, ProjectsMutateRpc,
};
use talia_store::rusqlite::Connection;

use crate::client::Client;
use crate::first_turn::use_fake_claude;
use crate::server::{Home, Server};

const OLD: &str = "project-imported";

async fn thread(client: &mut Client, id: &str, project: &str, folder: Option<&Path>) {
    let made = client
        .call::<OrchestrationDispatchCommandRpc>(json!({
            "type": "thread.create", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command-{id}"), "threadId": id, "projectId": project,
            "title": id,
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-sonnet-4-6"},
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": null, "worktreePath": folder,
        }))
        .await;
    assert!(made.is_some(), "{}", client.report);
}

fn database(home: &Home) -> Connection {
    Connection::open(home.state_dir().join("statev2.sqlite")).expect("the database")
}

/// The rows of a question whose columns are all text.
fn rows(home: &Home, sql: &str) -> Vec<Vec<Option<String>>> {
    let db = database(home);
    let mut statement = db.prepare(sql).expect("a statement");
    let columns = statement.column_count();
    let rows = statement.query_map([], |row| (0..columns).map(|at| row.get(at)).collect());
    let rows = rows.expect("an answer").collect::<Result<_, _>>();
    rows.expect("the rows")
}

fn threads(home: &Home) -> Vec<Vec<Option<String>>> {
    rows(
        home,
        "SELECT thread_id, project_id, payload_json ->> '$.projectId',
           payload_json ->> '$.worktreePath', updated_at
         FROM orchestration_v2_projection_threads ORDER BY thread_id",
    )
}

fn events(home: &Home) -> Vec<Vec<Option<String>>> {
    rows(
        home,
        "SELECT event_type, stream_id FROM orchestration_events
         WHERE command_id LIKE 'server:one-no-project:%' ORDER BY sequence",
    )
}

fn some(text: impl Into<String>) -> Option<String> {
    Some(text.into())
}

#[tokio::test]
async fn an_early_import_ends_with_one_no_project_and_all_threads_where_they_worked() {
    let home = Home::new();
    use_fake_claude(&home);
    let source = home.path().join("source");
    let theirs = source.join("scratch");
    let folder = theirs.join("a-talk");
    std::fs::create_dir_all(&folder).expect("a folder");

    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    let created = client
        .call::<ProjectsMutateRpc>(json!({
            "type": "project.create", "commandId": "command-project", "projectId": OLD,
            "title": "No project", "workspaceRoot": theirs,
        }))
        .await;
    assert!(created.is_some(), "{}", client.report);
    let made = client.call::<ProjectsEnsureScratchRpc>(json!({})).await;
    let made = serde_json::to_value(made.expect("the server's own")).expect("JSON");
    let own = made["projectId"].as_str().expect("its id").to_owned();
    assert_ne!(own, OLD);
    let ours = home.base_dir().join("scratch");
    let new = ours.join("a-new-talk");
    std::fs::create_dir_all(&new).expect("a folder");
    thread(&mut client, "1-old", OLD, Some(&folder)).await;
    thread(&mut client, "2-old-in-the-root", OLD, None).await;
    thread(&mut client, "3-new", &own, Some(&new)).await;
    thread(&mut client, "4-new-in-the-root", &own, None).await;
    drop(client);
    server.stop().await;

    let before = threads(&home);
    let task = "INSERT INTO scheduled_tasks (task_id, title, prompt, enabled, schedule_json,
          project_id, workspace_strategy_json, model_selection_json, runtime_mode,
          interaction_mode, created_by, creation_source, created_at, updated_at,
          last_run_status, run_count)
        VALUES ('task', 'Made up', 'Hello', 0, '{\"type\":\"interval\",\"everyMs\":3600000}', ?1,
          '{\"type\":\"root\"}', '{\"instanceId\":\"claudeAgent\",\"model\":\"claude-sonnet-4-6\"}',
          'full-access', 'default', 'user', 'web', '2026-01-01T00:00:00.000Z',
          '2026-01-01T00:00:00.000Z', 'never', 0)";
    let db = database(&home);
    db.execute(task, [&own]).expect("a task");
    let extra = json!([{"path": home.project(), "name": "extra"}]);
    let changes = "UPDATE projection_projects SET
        created_at = CASE project_id WHEN ?1 THEN '2025-06-01T00:00:00.000Z' ELSE created_at END,
        tracked_folders_json = CASE project_id WHEN ?1 THEN '[]' ELSE ?2 END";
    db.execute(changes, [OLD, &talia_json::stringify(&extra)])
        .expect("an older project");
    drop(db);
    // Not imported: two folders of that name are two projects.
    Server::start(&home).await.stop().await;
    assert_eq!(threads(&home), before);
    assert_eq!(events(&home), Vec::<Vec<_>>::new());

    let imported = json!({
        "source": source, "importedAt": "2026-01-01T00:00:00.000Z",
        "threads": [], "nativeSessions": [], "folders": [],
    });
    let text = talia_json::stringify(&imported);
    std::fs::write(home.state_dir().join("imported.json"), text).expect("the file");
    Server::start(&home).await.stop().await;

    let path = |path: &Path| path.display().to_string();
    let folders = [&folder, &theirs, &new, &ours];
    let expected: Vec<Vec<Option<String>>> = { before.iter().zip(folders) }
        .map(|(row, folder)| {
            let (id, at) = (row[0].clone(), row[4].clone());
            vec![id, some(OLD), some(OLD), some(path(folder)), at]
        })
        .collect();
    assert_eq!(threads(&home), expected);
    let projects = "SELECT project_id, workspace_root, tracked_folders_json
        FROM projection_projects WHERE deleted_at IS NULL";
    let left = rows(&home, projects);
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0][..2], [some(OLD), some(path(&ours))]);
    let tracked: Value =
        serde_json::from_str(left[0][2].as_deref().expect("a list")).expect("JSON");
    assert_eq!(
        tracked,
        json!([
            {"path": theirs, "name": "scratch"},
            {"path": home.project(), "name": "extra"},
        ])
    );
    let tasks = rows(&home, "SELECT project_id FROM scheduled_tasks");
    assert_eq!(tasks, [[some(OLD)]]);
    let told = [
        [some("project.deleted"), some(own.as_str())],
        [some("project.meta-updated"), some(OLD)],
    ];
    assert_eq!(events(&home), told);
    assert!(folder.is_dir() && new.is_dir());

    // The server knows it as its own, and there is nothing more to do.
    let server = Server::start(&home).await;
    let mut client = Client::connect(&server).await;
    let again = client.call::<ProjectsEnsureScratchRpc>(json!({})).await;
    let again = serde_json::to_value(again.expect("No project")).expect("JSON");
    assert_eq!(again["projectId"], OLD);

    // A project that a person makes of the other server's folder is not the
    // imported one.
    let created = client
        .call::<ProjectsMutateRpc>(json!({
            "type": "project.create", "commandId": "command-mine", "projectId": "project-mine",
            "title": "Mine", "workspaceRoot": theirs,
        }))
        .await;
    assert!(created.is_some(), "{}", client.report);
    drop(client);
    server.stop().await;
    let both = rows(&home, projects);
    assert_eq!(both.len(), 2, "{both:?}");
    Server::start(&home).await.stop().await;
    assert_eq!(rows(&home, projects), both);
    assert_eq!(threads(&home), expected);
    assert_eq!(events(&home), told);
}
