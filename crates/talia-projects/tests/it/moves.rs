//! `threads.moveWorkspace` against `upstream/make-move.mjs`: what each request
//! is answered and what is sent to the orchestrator and the scheduled tasks.

use anyhow::Result;
use serde_json::{Value, json};
use talia_model::{Thread, ThreadRecords};

use crate::managed::{Server, list, locked, text};

/// A call as the recorder writes it: the ids of commands are new each time.
fn without_ids(mut call: Value) -> Value {
    if let Some(id) = call["dispatch"]["commandId"].as_str() {
        let kind = id.split(':').next().unwrap_or_default();
        call["dispatch"]["commandId"] = json!(format!("{kind}:{{id}}"));
    }
    call
}

#[tokio::test]
async fn a_thread_moves_as_upstream_moves_it() -> Result<()> {
    let recorded: Value = serde_json::from_str(include_str!("../fixtures/move.json"))?;
    let home = std::env::var("HOME").unwrap_or_default();
    assert!(list(&recorded).count() > 25);
    for case in list(&recorded) {
        let why = text(&case["why"]);
        // Nothing here archives a project.
        if why == "an archived project" {
            continue;
        }
        let server = Server::new().await?;
        for (id, root) in [
            ("project-one", "{base}/one"),
            ("project-two", "{base}/two"),
            ("project-scratch", "{base}/scratch"),
        ] {
            server.project(id, &server.path(root)).await?;
        }
        for folder in list(&case["gone"]) {
            std::fs::remove_dir_all(server.path(text(folder)))?;
        }
        // Only the test below `~` would need a home of its own.
        let under_home = why == "a folder under the home";
        if !under_home {
            for folder in list(&case["folders"]) {
                std::fs::create_dir_all(server.path(text(folder)))?;
            }
        }
        if let [from, to] = case["link"].as_array().map_or(&[][..], Vec::as_slice) {
            std::os::unix::fs::symlink(server.path(text(from)), server.path(text(to)))?;
        }
        for thread in list(&case["threads"]) {
            let thread: Thread = serde_json::from_str(&server.path(&thread.to_string()))?;
            let id = thread.id.clone();
            let mut records = ThreadRecords::of(thread);
            if let Some(runs) = case["runs"].get(id.as_str()) {
                records.runs = serde_json::from_value(runs.clone())?;
            }
            locked(&server.world.order).push(id.clone());
            locked(&server.world.threads).insert(id, records);
        }
        for id in list(&case["capture"]) {
            locked(&server.world.saving).push(serde_json::from_value(id.clone())?);
        }
        *locked(&server.world.refuses) =
            Some(case["dispatch"].clone()).filter(|why| !why.is_null());
        *locked(&server.world.tasks_fail) = case["tasksFail"] == true;

        let mut target = case["target"].clone();
        if let Some(path) = target["path"].as_str() {
            let path = if under_home {
                "~/talia-test-no-such-folder".to_owned()
            } else {
                server.path(path)
            };
            target["path"] = json!(path);
        }
        let payload = json!({ "threadId": "thread-main", "target": target });
        let answer = server.call("threads.moveWorkspace", payload).await?;
        if under_home {
            let said = text(&answer["failure"]["message"]);
            let wanted = format!("{home}/talia-test-no-such-folder");
            assert!(said.ends_with(&wanted), "{why}: {answer}");
            continue;
        }

        let theirs: Value = serde_json::from_str(&server.path(&case["result"].to_string()))?;
        if theirs.get("success").is_some() {
            assert_eq!(answer, theirs, "{why}");
        } else {
            for key in ["_tag", "message"] {
                assert_eq!(
                    answer["failure"][key], theirs["failure"][key],
                    "{why}: {answer}"
                );
            }
            assert_eq!(
                answer["failure"]["cause"]["name"], theirs["failure"]["cause"]["name"],
                "{why}"
            );
        }

        let wanted: Vec<Value> = list(&case["calls"])
            // The project's update is real here: its row is looked at below.
            .filter(|call| call["update"].is_null())
            .map(|call| {
                let call: Value = serde_json::from_str(&server.path(&call.to_string()))?;
                Ok(match call.get("moveThreadTasks") {
                    Some(tasks) => json!({
                        "tasksOf": tasks["threadIds"],
                        "projectId": tasks["projectId"],
                    }),
                    None => call,
                })
            })
            .collect::<Result<_>>()?;
        let sent: Vec<Value> = locked(&server.world.calls)
            .iter()
            .cloned()
            .map(without_ids)
            .collect();
        assert_eq!(sent, wanted, "{why}");
        for update in list(&case["calls"]).filter_map(|call| call.get("update")) {
            let row = server.projects()?.row(text(&update["projectId"])).await?;
            let root = row.map(|row| row.workspace_root);
            assert_eq!(
                root,
                Some(server.path(text(&update["workspaceRoot"]))),
                "{why}"
            );
        }
    }
    Ok(())
}
