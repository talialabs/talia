//! `launch.json` holds what upstream's `ThreadLaunchService` sent, and
//! answered, for each scenario of `upstream/scenarios.mjs`. The launcher must
//! send the same commands and give the same answers.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Need, ServerOptions, Want};
use talia_kernel::{Cause, Env, ProjectFolders, SettingsReader};
use talia_launch::{Launcher, Services};
use talia_model::*;
use talia_prims::ManualClock;

use crate::world::{Ids, Replay, lock, parse};

struct Folders(HashMap<ProjectId, String>);

#[async_trait]
impl ProjectFolders for Folders {
    async fn workspace_root(&self, project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok(self.0.get(project_id).cloned())
    }
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

pub fn workspace(root: &Path, project: &str, kind: &str) -> PathBuf {
    let folder = root.join(project.replace(':', "-"));
    if kind != "missing" {
        std::fs::create_dir_all(&folder).unwrap();
    }
    if kind == "git" {
        let status = Process::new("git")
            .args(["init", "-q", "-b", "trunk"])
            .current_dir(&folder)
            .status()
            .unwrap();
        assert!(status.success());
    }
    folder
}

struct Scenario {
    replay: Arc<Replay>,
    ids: Arc<Ids>,
    launcher: Launcher,
}

fn last_part(id: &Value) -> String {
    id.as_str().unwrap().rsplit(':').next().unwrap().to_owned()
}

async fn run(scenario: &Value) {
    let name = scenario["name"].as_str().unwrap();
    let root = tempfile::tempdir().unwrap();
    let steps = scenario["steps"].as_array().unwrap();
    let folders = steps
        .iter()
        .filter_map(|step| {
            let project = step["project"].as_str()?;
            let folder = workspace(root.path(), project, step["workspace"].as_str()?);
            Some((
                ProjectId::new(project).unwrap(),
                folder.to_str()?.to_owned(),
            ))
        })
        .collect();
    let replay = Arc::new(Replay::new());
    let ids = Arc::new(Ids::default());
    let env = Env {
        clock: Arc::new(ManualClock::at(0)),
        uuids: ids.clone(),
    };
    let options = ServerOptions {
        host: None,
        port: 0,
        base_dir: root.path().join("base"),
        state_dir: root.path().join("state"),
        cwd: root.path().to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    };
    let services = Services {
        dispatcher: Need::ready(replay.clone()),
        sink: Need::ready(Arc::new(replay.sink.clone())),
        reads: Need::ready(replay.reads.clone()),
        env: Need::ready(Arc::new(env)),
        options: Need::ready(Arc::new(options)),
        projects: Want::ready(Arc::new(Folders(folders))),
        settings: Want::ready(Arc::new(Settings(Arc::new(parse(&scenario["settings"]))))),
        policy: Want::absent(),
        scopes: Want::absent(),
    };
    let scenario_state = Scenario {
        replay,
        ids,
        launcher: Launcher::new(services),
    };
    let mut launched = HashSet::new();
    for (index, step) in steps.iter().enumerate() {
        let at = format!("{name}, step {index}");
        for dispatch in step["setup"].as_array().into_iter().flatten() {
            scenario_state.replay.apply(dispatch).await;
        }
        if !step["launch"].is_null() {
            check(&scenario_state, step, &mut launched, &at).await;
        }
    }
}

async fn check(state: &Scenario, step: &Value, launched: &mut HashSet<String>, at: &str) {
    let Scenario {
        replay,
        ids,
        launcher,
    } = state;
    let launch = &step["launch"];
    let dispatches = step["dispatches"].as_array().unwrap();
    *lock(&replay.recorded) = dispatches.iter().cloned().collect();

    // The ids upstream drew for this launch: the thread's on the first attempt,
    // the message's on every one.
    let first = launched.insert(launch["commandId"].as_str().unwrap().to_owned());
    if let Some(claim) = dispatches.first().map(|dispatch| &dispatch["command"]) {
        let mut drawn = Vec::new();
        if first && launch.get("threadId").is_none() {
            drawn.push(last_part(&claim["threadId"]));
        }
        if launch["initialMessage"].is_object() && launch["initialMessage"]["messageId"].is_null() {
            drawn.push(last_part(&claim["initialMessage"]["messageId"]));
        }
        *lock(&ids.0) = drawn.into();
    }

    let input = parse(launch);
    let answer = launcher.launch(input).await;
    match (&step["answer"]["ok"], answer) {
        (expected @ Value::Object(_), Ok(answer)) => {
            assert!(
                answer == *expected,
                "{at}: {}",
                difference(&answer, expected)
            );
        }
        (Value::Null, Err(error)) => {
            let command_id = parse(&launch["commandId"]);
            let project_id = parse(&launch["projectId"]);
            assert_eq!(
                error.wire(&command_id, &project_id),
                step["answer"]["error"],
                "{at}"
            );
        }
        (expected, answer) => panic!(
            "{at}: got {answer:?}, upstream {expected} {}; {:?}",
            step["answer"]["error"],
            lock(&replay.failures)
        ),
    }
    replay.open.send_replace(true);
    launcher.settled().await;
    replay.open.send_replace(false);
    assert_eq!(*lock(&replay.failures), Vec::<String>::new(), "{at}");
    assert_eq!(lock(&replay.recorded).len(), 0, "{at}: commands not sent");
}

/// The first place two answers differ.
fn difference(ours: &Value, theirs: &Value) -> String {
    match (ours, theirs) {
        (Value::Object(a), Value::Object(b)) => a
            .keys()
            .chain(b.keys())
            .find(|key| a.get(*key) != b.get(*key))
            .map(|key| {
                let inner = difference(&ours[key], &theirs[key]);
                format!(".{key}{inner}")
            })
            .unwrap_or_default(),
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => (0..a.len())
            .find(|i| a[*i] != b[*i])
            .map(|i| format!("[{i}]{}", difference(&a[i], &b[i])))
            .unwrap_or_default(),
        _ => format!(" is {ours}, upstream {theirs}"),
    }
}

#[tokio::test]
async fn launches_as_upstream_does() {
    let recorded: Value = serde_json::from_str(include_str!("../launch.json")).unwrap();
    for scenario in recorded.as_array().unwrap() {
        run(scenario).await;
    }
}
