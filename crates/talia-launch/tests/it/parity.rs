//! `launch.json` holds what upstream's `ThreadLaunchService` sent, and
//! answered, for each scenario of `upstream/scenarios.mjs`. The launcher must
//! send the same commands and give the same answers.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, ServerOptions, Want};
use talia_kernel::{AttachmentTexts, Cause, Env, ProjectFolders, SettingsReader};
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
    attachments: PathBuf,
    texts: Arc<Texts>,
}

/// How many files each call asked the text of.
#[derive(Default)]
struct Texts(Mutex<Vec<usize>>);

#[async_trait]
impl AttachmentTexts for Texts {
    async fn prepare(&self, attachments: &[ChatAttachment]) {
        lock(&self.0).push(attachments.len());
    }
}

fn listing(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The ids upstream drew for its copies of this launch's uploads: from the
/// message it sent, or else from the files it left.
fn claim_ids(step: &Value, before: &[String]) -> Vec<String> {
    let pending = step["launch"]["initialMessage"]["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| {
            let id = a["id"].as_str().unwrap();
            id.starts_with("pending-") && id.len() >= "pending-".len() + 36
        })
        .count();
    if pending == 0 {
        return Vec::new();
    }
    let uuid = |id: &str| id["thread-web-".len()..][..36].to_owned();
    let dispatches = step["dispatches"].as_array().unwrap();
    let sent = dispatches.iter().find_map(|dispatch| {
        let command = &dispatch["command"];
        command["initialMessage"]["attachments"]
            .as_array()
            .or_else(|| command["attachments"].as_array())
    });
    let mut drawn: Vec<String> = match sent {
        Some(sent) => sent
            .iter()
            .map(|a| uuid(a["id"].as_str().unwrap()))
            .collect(),
        None => step["attachments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .filter(|name| name.starts_with("thread-web-") && !before.iter().any(|b| b == name))
            .map(uuid)
            .collect(),
    };
    // A claim that fails leaves no trace of its ids.
    while drawn.len() < pending {
        drawn.push(format!("00000000-0000-4000-8000-{:012}", drawn.len()));
    }
    drawn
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
        worktrees: Want::absent(),
        names: Want::absent(),
    };
    let attachments = root.path().join("state").join("attachments");
    std::fs::create_dir_all(&attachments).unwrap();
    let texts = Arc::new(Texts::default());
    let launcher = Launcher::new(services).with_texts(Want::ready(texts.clone()));
    let scenario_state = Scenario {
        replay,
        ids,
        launcher,
        attachments,
        texts,
    };
    let mut launched = HashSet::new();
    for (index, step) in steps.iter().enumerate() {
        let at = format!("{name}, step {index}");
        if let Some(file) = step["upload"]["file"].as_str() {
            let text = step["upload"]["text"].as_str().unwrap();
            std::fs::write(scenario_state.attachments.join(file), text).unwrap();
        }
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
        attachments,
        texts,
    } = state;
    let launch = &step["launch"];
    let dispatches = step["dispatches"].as_array().unwrap();
    *lock(&replay.recorded) = dispatches.iter().cloned().collect();

    // The ids upstream drew for this launch: the thread's on the first attempt,
    // the message's on every one.
    let first = launched.insert(launch["commandId"].as_str().unwrap().to_owned());
    let mut drawn = claim_ids(step, &listing(attachments));
    if let Some(claim) = dispatches.first().map(|dispatch| &dispatch["command"]) {
        if first && launch.get("threadId").is_none() {
            drawn.push(last_part(&claim["threadId"]));
        }
        if launch["initialMessage"].is_object() && launch["initialMessage"]["messageId"].is_null() {
            drawn.push(last_part(&claim["initialMessage"]["messageId"]));
        }
    }
    *lock(&ids.0) = drawn.into();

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
    // Upstream's claim of an upload makes the text of a document.
    let sent = launch["initialMessage"]["attachments"].as_array();
    let claimed = sent.into_iter().flatten().any(|file| {
        let id = file["id"].as_str().unwrap();
        id.starts_with("pending-") && id.len() >= "pending-".len() + 36
    });
    let asked = std::mem::take(&mut *lock(&texts.0));
    if claimed && !step["answer"]["ok"].is_null() {
        assert_eq!(asked, [sent.map_or(0, Vec::len)], "{at}");
    } else if !claimed {
        assert_eq!(asked, [0; 0], "{at}");
    }
    replay.open.send_replace(true);
    launcher.settled().await;
    replay.open.send_replace(false);
    assert_eq!(*lock(&replay.failures), Vec::<String>::new(), "{at}");
    assert_eq!(lock(&replay.recorded).len(), 0, "{at}: commands not sent");
    assert_eq!(json!(listing(attachments)), step["attachments"], "{at}");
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
