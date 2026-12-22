//! The repositories of a thread beside upstream's answers, which
//! `tests/upstream/repositories.sh` records.

use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};
use talia_model::ProjectId;
use talia_store::Query as _;

use crate::fixture::Server;

#[tokio::test]
async fn are_those_of_upstream() -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream");
    let read = |name: &str| -> Result<Value> {
        Ok(serde_json::from_slice(&std::fs::read(folder.join(name))?)?)
    };
    let cases = read("repositories.json")?;
    let expected = read("repositories.expected.json")?;
    let server = Server::new(json!({})).await?;
    let lines = cases["setup"].as_array().expect("lines").iter();
    let lines: Vec<&str> = lines.filter_map(Value::as_str).collect();
    server.sh(&lines.join("\n"))?;
    let at = |name: &Value| format!("{}/{}", server.root, name.as_str().expect("a folder"));

    let projects = cases["projects"].as_object().expect("projects");
    for (id, project) in projects {
        let tracked = project["tracked"].as_array().expect("folders").iter();
        let tracked: Vec<_> = tracked
            .map(|name| json!({ "path": at(name), "name": name }))
            .collect();
        let root = project["root"].as_str().expect("a folder");
        server.project(id, root, &json!(tracked)).await?;
    }
    let task = &cases["taskFolder"];
    let root = at(&task["root"]);
    let checkouts = task["repositories"].as_object().expect("repositories");
    let checkouts = checkouts.iter().map(|(name, source)| {
        json!({
            "name": name,
            "repositoryPath": at(source),
            "worktreePath": format!("{root}/{name}"),
        })
    });
    let checkouts = json!(checkouts.collect::<Vec<_>>()).to_string();
    let project = task["project"].as_str().expect("an id").to_owned();
    let anchor = at(&projects[&project]["root"]);
    let made = server.store.write(move |tx| {
        tx.run(
            "INSERT INTO task_folders (root, real_root, project_id, project_root, anchor,
                                       project_path, project_is_worktree, repositories_json,
                                       created_at)
             VALUES (?1, ?1, ?2, ?3, ?3, ?1, 0, ?4, '1970-01-01T00:00:00.000Z')",
            [root, project, anchor, checkouts],
        )
    });
    made.await.map_err(|error: talia_store::Error| error)?;

    for (name, asked) in cases["asked"].as_object().expect("threads") {
        let project = ProjectId::new(asked[0].as_str().expect("an id"))?;
        let worktree = (!asked[1].is_null()).then(|| at(&asked[1]));
        let found = server.repositories.of_thread(&project, worktree.as_deref());
        let found = found.await.expect("an answer");
        let ours: Vec<_> = found
            .into_iter()
            .map(|it| {
                json!({ "name": it.name, "path": it.path, "repositoryPath": it.repository_path })
            })
            .collect();
        let theirs = expected[name].to_string().replace("$ROOT", &server.root);
        assert_eq!(json!(ours), theirs.parse::<Value>()?, "{name}");
    }
    Ok(())
}
