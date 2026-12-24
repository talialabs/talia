//! There is one "No project" after an import, that of the server on the copy.

use serde_json::json;
use talia_store::HEAD;
use talia_store::rusqlite::Connection;

use crate::busy::load;
use crate::home::Home;

/// The folder of the one project, and what is tracked in it.
fn project(db: &Connection) -> (String, String) {
    let sql = "SELECT workspace_root, tracked_folders_json FROM projection_projects";
    db.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
}

fn folder(db: &Connection, thread: &str) -> Option<String> {
    let sql = "SELECT payload_json ->> '$.worktreePath'
               FROM orchestration_v2_projection_threads WHERE thread_id = ?1";
    db.query_row(sql, [thread], |row| row.get(0)).unwrap()
}

/// A home with one project in this folder and a thread that has a folder below it.
async fn home(below: &str) -> Home {
    let home = Home::at(HEAD).await;
    let root = home.from().join(below);
    std::fs::create_dir_all(&root).unwrap();
    let root = root.to_string_lossy();
    let db = home.database();
    load(&db);
    let tracked = json!([
        {"path": format!("{root}/shop"), "name": "shop", "discovered": true},
        {"path": "/added", "name": "added"},
    ]);
    db.execute(
        "UPDATE projection_projects SET workspace_root = ?1, tracked_folders_json = ?2",
        [&*root, &tracked.to_string()],
    )
    .unwrap();
    db.execute(
        "UPDATE orchestration_v2_projection_threads
         SET payload_json = json_set(payload_json, '$.worktreePath',
           CASE thread_id WHEN 'parity-tree' THEN ?1 || '/tree' END)",
        [&*root],
    )
    .unwrap();
    home
}

#[tokio::test(flavor = "multi_thread")]
async fn it_moves_to_the_new_home_and_its_threads_stay_where_they_work() {
    let mut home = home("scratch").await;
    let old = home.from().join("scratch").display().to_string();
    let before = home.database();
    let thread = "INSERT INTO projection_threads
          (thread_id, project_id, title, model_selection_json, created_at, updated_at)
        SELECT 'old-format', project_id, 'Made up', '{}', 'then', 'then' FROM projection_projects";
    before.execute(thread, []).unwrap();
    home.import().await.unwrap();
    let new = home.to().join("scratch").display().to_string();
    let db = home.imported();
    let added = json!({"path": "/added", "name": "added"});
    let first = json!({"path": old, "name": "scratch"});
    let tracked = json!([added, first]).to_string();
    assert_eq!(project(&db), (new.clone(), tracked));
    assert_eq!(folder(&db, "parity-tree"), Some(format!("{old}/tree")));
    assert_eq!(folder(&db, "parity-talk"), Some(old.clone()));
    let sql = "SELECT worktree_path FROM projection_threads WHERE thread_id = 'old-format'";
    let folder_of_old: String = db.query_row(sql, [], |row| row.get(0)).unwrap();
    assert_eq!(folder_of_old, old);
    // The app it came from keeps its own.
    assert_eq!(project(&before).0, old);
    assert_eq!(folder(&before, "parity-talk"), None);

    // Also from one talia to the next.
    home.imported_becomes_source();
    home.import().await.unwrap();
    let next = home.to().join("scratch").display().to_string();
    let db = home.imported();
    let second = json!({"path": new, "name": "scratch"});
    let tracked = json!([added, first, second]).to_string();
    assert_eq!(project(&db), (next, tracked));
    assert_eq!(folder(&db, "parity-talk"), Some(old));
}

/// The server goes by the name it is given, also where that is a link.
#[tokio::test(flavor = "multi_thread")]
async fn a_linked_home_keeps_its_name() {
    let home = home("scratch").await;
    std::fs::create_dir(home.path("data")).unwrap();
    std::os::unix::fs::symlink(home.path("data"), home.to()).unwrap();
    home.import().await.unwrap();
    let new = home.to().join("scratch").display().to_string();
    assert_eq!(project(&home.imported()).0, new);
}

#[tokio::test(flavor = "multi_thread")]
async fn any_other_project_stays() {
    let home = home("scratch/shop").await;
    let before = project(&home.database());
    home.import().await.unwrap();
    let db = home.imported();
    assert_eq!(project(&db), before);
    assert_eq!(folder(&db, "parity-talk"), None);
}
