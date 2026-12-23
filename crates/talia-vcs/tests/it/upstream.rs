//! Plays `upstream/cases/*.json` and expects what upstream's server sent a web
//! app for them.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use regex::Regex;
use serde_json::{Value, json};

use crate::fixture::{Server, Subscription};

/// How long a subscription may take to reach the recorded state. Only a failing
/// test waits this long.
const PATIENCE: Duration = Duration::from_secs(60);

/// What a client holds after `items`, as its reducer applies them.
fn folded(items: &[Value]) -> Value {
    let mut state = Value::Null;
    for item in items {
        match item["_tag"].as_str() {
            Some("localUpdated") => state["local"] = item["local"].clone(),
            Some("remoteUpdated") => state["remote"] = item["remote"].clone(),
            Some("snapshot") => {
                state = json!({ "local": item["local"], "remote": item["remote"] });
            }
            _ => state = item.clone(),
        }
    }
    state
}

/// Without what differs for good reasons: revisions count reads, and digests
/// and git's messages contain the temporary paths.
fn comparable(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            // What the redesigned web app reads and the pin does not send yet.
            fields.remove("lastCommitAt");
            if fields.contains_key("insertions") && fields.contains_key("path") {
                fields.remove("status");
            }
            for (name, value) in fields.iter_mut() {
                if ["refsRevision", "refsDigest", "stderrLength"].contains(&name.as_str())
                    && !value.is_null()
                {
                    *value = "some".into();
                }
                comparable(value);
            }
        }
        Value::Array(values) => values.iter_mut().for_each(comparable),
        _ => {}
    }
}

struct Play {
    server: Server,
    open: HashMap<String, Subscription>,
    /// Worktrees the steps made, by the name later steps use.
    worktrees: Vec<(String, String)>,
    any_revision: bool,
}

impl Play {
    /// `value` as the recording has it.
    fn recorded_form(&self, value: &Value) -> Result<Value> {
        let text = value
            .to_string()
            .replace(&self.server.root, "$ROOT")
            .replace(&self.server.base, "$BASE");
        // Folder names end in a hash of the temporary paths.
        let hash = Regex::new(r#"(\$BASE/worktrees/[^"]*)-[0-9a-f]{16}"#)?;
        let mut value = serde_json::from_str(&hash.replace_all(&text, "$1-$$HASH"))?;
        comparable(&mut value);
        if self.any_revision {
            without_revision(&mut value);
        }
        Ok(value)
    }

    async fn settle(&mut self, name: &str, expected: &Value) -> Result<Value> {
        let mut seen = self
            .open
            .get(name)
            .with_context(|| format!("{name} is not open"))?
            .seen
            .clone();
        let mut last = Value::Null;
        let reached = async {
            loop {
                let items = seen.borrow_and_update().clone();
                if let Some(first) = items.first() {
                    let now = json!({ "first": first, "state": folded(&items) });
                    last = self.recorded_form(&now)?;
                    if last == *expected {
                        return Ok(());
                    }
                }
                seen.changed().await?;
            }
        };
        match tokio::time::timeout(PATIENCE, reached).await {
            Ok(done) => done.map(|()| last),
            Err(_) => Ok(last),
        }
    }

    async fn step(&mut self, step: &Value, expected: &Value) -> Result<Value> {
        let mut step = step.to_string();
        for (name, path) in &self.worktrees {
            step = step.replace(name, path);
        }
        let step: Value = serde_json::from_str(&step)?;
        let text = |key: &str| step[key].as_str();
        if let Some(line) = text("sh") {
            self.server.sh(line)?;
        } else if let Some(thread) = text("thread") {
            let project = text("project").context("a thread has a project")?;
            let worktree = text("worktree");
            self.server
                .thread(thread, project, worktree, "completed")
                .await?;
        } else if let Some(project) = text("project") {
            let folder = text("folder").context("a project has a folder")?;
            let tracked = match &step["tracked"] {
                Value::Null => json!([]),
                tracked => tracked.clone(),
            };
            self.server.project(project, folder, &tracked).await?;
        } else if let Some(method) = text("call") {
            let folder = step["payload"]["path"].as_str().unwrap_or_default();
            let made = self.worktrees.iter().any(|(_, path)| path == folder);
            if made && step["payload"]["force"] == true {
                // Upstream throws away what is not committed; talia keeps it.
                let refused = self.server.call(method, step["payload"].clone()).await;
                ensure!(refused["_tag"] == "Failure", "removed with its changes");
                self.server
                    .sh(&format!("cd '{folder}'; git checkout -q ."))?;
            }
            let exit = self.server.call(method, step["payload"].clone()).await;
            let made = exit["value"]["worktree"]["path"].as_str();
            if let (Some(name), Some(path)) = (text("worktree"), made) {
                self.worktrees.push((name.to_owned(), path.to_owned()));
            }
            return self.recorded_form(&exit);
        } else if let (Some(name), Some(method)) = (text("open"), text("method")) {
            let subscription = self.server.subscribe(method, step["payload"].clone());
            self.open.insert(name.to_owned(), subscription);
        } else if let Some(name) = text("settle") {
            return self.settle(name, expected).await;
        } else if let Some(name) = text("close") {
            self.open.remove(name);
        }
        Ok(Value::Null)
    }
}

/// Whether the revision is there depends on which of two overlapping reads
/// ends first when a new branch and a switch follow each other at once.
fn without_revision(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            fields.remove("refsRevision");
            fields.values_mut().for_each(without_revision);
        }
        Value::Array(values) => values.iter_mut().for_each(without_revision),
        _ => {}
    }
}

async fn plays(name: &str) -> Result<()> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/upstream");
    let file = |kind: &str| std::fs::read_to_string(folder.join(kind).join(format!("{name}.json")));
    let case = file("cases")?;
    let mut expected: Value = serde_json::from_str(&file("expected")?)?;
    comparable(&mut expected);
    let any_revision = name == "refs";
    if any_revision {
        without_revision(&mut expected);
    }
    let settings = &serde_json::from_str::<Value>(&case)?["settings"];
    let settings = if settings.is_null() {
        json!({})
    } else {
        settings.clone()
    };
    let server = Server::new(settings).await?;
    let case: Value = serde_json::from_str(&case.replace("$ROOT", &server.root))?;
    let lines = |value: &Value| value.as_array().cloned().unwrap_or_default();
    for line in lines(&case["setup"]) {
        server.sh(line.as_str().context("a setup line is text")?)?;
    }
    let mut play = Play {
        server,
        open: HashMap::new(),
        worktrees: Vec::new(),
        any_revision,
    };
    let (steps, expected) = (lines(&case["steps"]), lines(&expected));
    ensure!(
        !steps.is_empty() && steps.len() == expected.len(),
        "record it again"
    );
    for (index, (step, expected)) in steps.iter().zip(&expected).enumerate() {
        let got = play.step(step, expected).await?;
        if got != *expected {
            let pretty = |value| serde_json::to_string_pretty(value).unwrap_or_default();
            return Err(anyhow!(
                "step {index} {step}\nexpected {}\ngot {}",
                pretty(expected),
                pretty(&got)
            ));
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_plain_repository() -> Result<()> {
    plays("status-plain").await
}

#[tokio::test]
async fn a_folder_without_a_repository() -> Result<()> {
    plays("status-no-repository").await
}

#[tokio::test]
async fn a_branch_with_an_upstream() -> Result<()> {
    plays("status-remote").await
}

#[tokio::test]
async fn hosts_that_are_known_by_name() -> Result<()> {
    plays("status-provider").await
}

#[tokio::test]
async fn branches() -> Result<()> {
    plays("refs").await
}

#[tokio::test]
async fn pulls() -> Result<()> {
    plays("pull").await
}

#[tokio::test]
async fn a_new_repository() -> Result<()> {
    plays("init").await
}

#[tokio::test]
async fn worktrees() -> Result<()> {
    plays("worktrees").await
}

#[tokio::test]
async fn worktrees_somebody_uses() -> Result<()> {
    plays("used-worktrees").await
}

#[tokio::test]
async fn the_folders_of_a_project() -> Result<()> {
    plays("folders").await
}
