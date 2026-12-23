//! The folders of a project beside upstream's answers, which
//! `tests/upstream/project-folders.sh` records.

use std::path::Path;

use anyhow::Result;
use serde_json::{Value, json};
use talia_contracts::ProjectTrackedFolder;
use talia_vcs::{discover_folders, every_project_folder, project_folders};

use crate::fixture::Server;

#[tokio::test]
async fn are_those_of_upstream() -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream");
    let read = |name: &str| -> Result<Value> {
        Ok(serde_json::from_slice(&std::fs::read(folder.join(name))?)?)
    };
    let cases = read("project-folders.json")?;
    let expected = read("project-folders.expected.json")?;
    let server = Server::new(json!({})).await?;
    let lines = cases["setup"].as_array().expect("lines").iter();
    let lines: Vec<&str> = lines.filter_map(Value::as_str).collect();
    server.sh(&lines.join("\n"))?;

    for (name, project) in cases["projects"].as_object().expect("projects") {
        let at = |name: &Value| format!("{}/{}", server.root, name.as_str().expect("a folder"));
        let root = at(&project["root"]);
        let mut stored = project["stored"].clone();
        for folder in stored.as_array_mut().expect("folders") {
            folder["path"] = json!(at(&folder["path"]));
        }
        let stored: Vec<ProjectTrackedFolder> = serde_json::from_value(stored)?;
        let theirs = expected[name].to_string().replace("$ROOT", &server.root);
        let theirs: Value = serde_json::from_str(&theirs)?;
        let found = discover_folders(&root).await;
        assert_eq!(json!(found), theirs["found"], "{name}, found");
        let all = project_folders(&root, stored.clone()).await;
        assert_eq!(json!(all), theirs["all"], "{name}, all");

        // What a move looks at is the same, but for the most that a project
        // tracks, and it does not take a folder it cannot read for an empty one.
        let every = every_project_folder(&root, stored).await;
        if name == "nothing there" {
            let error = every.expect_err("no folder").to_string();
            assert_eq!(error, format!("Could not look for repositories in {root}."));
            continue;
        }
        let every: Vec<_> = every?
            .into_iter()
            .map(|(path, name)| json!([path, name]))
            .collect();
        let named = |list: &Value| -> Vec<Value> {
            let folders = list.as_array().expect("folders").iter();
            folders.map(|it| json!([it["path"], it["name"]])).collect()
        };
        let mut theirs_all = named(&theirs["all"]);
        if name == "more than a project tracks" {
            let added = theirs_all.pop();
            theirs_all = named(&theirs["found"]);
            theirs_all.extend(added);
        }
        assert_eq!(every, theirs_all, "{name}, for a move");
    }
    Ok(())
}
