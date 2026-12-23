//! The service over a real checkout, held against what upstream's did with the
//! same commits (`tests/upstream/guide_service.mjs`).

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_contracts::ServerSettings;
use talia_git::{GitDriver, GitSettings};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{Env, GuideAnswer, GuideQuestion, ReviewGuideModel, SettingsReader};
use talia_model::ModelSelection;
use talia_prims::ManualClock;
use talia_store::{Options, StateDir, Store};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::{Guides, Host, Parts};

const RECORDED: &str = include_str!("../../tests/upstream/expected/guide_service.json");
const WHEN: &str = "2026-01-02T03:04:05Z";

fn git(cwd: &Path, args: &[&str]) -> String {
    let ran = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_AUTHOR_DATE", WHEN)
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_DATE", WHEN)
        .output()
        .unwrap();
    assert!(
        ran.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&ran.stderr)
    );
    String::from_utf8(ran.stdout).unwrap().trim().to_owned()
}

/// The recorder's repository, commit for commit. Answers with the head of the
/// pull request.
fn remote(root: &Path) -> String {
    let remote = root.join("remote");
    std::fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "--quiet", "--initial-branch=main"]);
    let commit = |path: &str, message: &str, contents: &str| {
        std::fs::write(remote.join(path), contents).unwrap();
        git(&remote, &["add", path]);
        git(&remote, &["commit", "--quiet", "-m", message]);
        git(&remote, &["rev-parse", "HEAD"])
    };
    let branch = |name: &str| git(&remote, &["checkout", "--quiet", "-b", name]);
    commit("base.txt", "base", "base");
    branch("stack-base");
    commit("lower.txt", "lower layer", "lower layer");
    branch("feature");
    let lines: String = (1..=10).map(|line| format!("line {line}\n")).collect();
    let head = commit("feature.txt", "the change", &lines);
    branch("upper");
    commit("upper.txt", "upper layer", "upper layer");
    git(&remote, &["checkout", "--quiet", "main"]);
    commit("unrelated.txt", "main moved on", "main moved on");
    head
}

struct Scripted {
    project: Option<(String, Value)>,
    detail: Value,
    activity: Value,
    stack: Value,
}

#[async_trait]
impl Host for Scripted {
    async fn project(&self, _: &str) -> Option<(String, Value)> {
        self.project.clone()
    }

    async fn detail(&self, _: &Value) -> Result<Value, Value> {
        Ok(self.detail.clone())
    }

    async fn activity(&self, _: &Value) -> Result<Value, Value> {
        Ok(self.activity.clone())
    }

    async fn stack(&self, _: &Value) -> Result<Value, Value> {
        Ok(self.stack.clone())
    }

    async fn forget(&self, _: &Value) {}
}

struct Model {
    answer: Value,
    refuses: Option<String>,
    /// Where the checkout is expected, and what it has to hold.
    under: PathBuf,
    /// Each answer takes a permit.
    gate: Semaphore,
    asked: Mutex<Vec<Value>>,
}

fn chosen() -> ModelSelection {
    serde_json::from_value(json!({
        "instanceId": "codex",
        "model": "gpt-6-luna",
        "options": [{ "id": "reasoningEffort", "value": "low" }],
    }))
    .unwrap()
}

#[async_trait]
impl ReviewGuideModel for Model {
    async fn chosen(&self, _: &str) -> Result<ModelSelection, String> {
        Ok(chosen())
    }

    async fn write(&self, question: GuideQuestion) -> Result<GuideAnswer, String> {
        assert!(question.cwd.starts_with(&self.under), "{:?}", question.cwd);
        assert!(question.cwd.join("feature.txt").is_file());
        let around = std::fs::metadata(question.cwd.parent().unwrap()).unwrap();
        assert_eq!(around.permissions().mode() & 0o777, 0o700, "ours alone");
        self.asked.lock().unwrap().push(json!({
            "prompt": question.prompt,
            "modelSelection": question.selection,
        }));
        self.gate.acquire().await.unwrap().forget();
        match &self.refuses {
            Some(detail) => Err(detail.clone()),
            None => Ok(GuideAnswer {
                value: self.answer.clone(),
                by: "Test",
            }),
        }
    }
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

fn settings(set: &Value) -> Arc<dyn SettingsReader> {
    let mut written = json!({ "reviewGuidesEnabled": true });
    for (key, value) in set.as_object().into_iter().flatten() {
        written[key] = value.clone();
    }
    let schema = talia_schema::schema("ServerSettings").unwrap();
    let decoded = schema.decode(&written).unwrap();
    Arc::new(Settings(Arc::new(serde_json::from_value(decoded).unwrap())))
}

/// One recorded case: its own clone, store and service.
struct Case {
    guides: Arc<Guides>,
    host: Arc<Scripted>,
    model: Arc<Model>,
    input: Value,
    workspace: PathBuf,
    worktrees: PathBuf,
    stopping: CancellationToken,
    writes: TaskTracker,
}

async fn case(root: &Path, recorded: &Value, case: &Value) -> Case {
    let name = case["name"].as_str().unwrap();
    let set = &case["set"];
    let workspace = root.join(name);
    let at = workspace.to_str().unwrap();
    git(root, &["clone", "--quiet", "remote", at]);
    // What the recorder names by the case.
    match name {
        "a-branch-as-head" => drop(git(&workspace, &["branch", "deadbee", "origin/feature"])),
        "no-remote" => drop(git(&workspace, &["remote", "remove", "origin"])),
        _ => {}
    }
    let merged = |base: &Value, over: &Value| {
        let mut merged = base.as_object().unwrap().clone();
        for (key, value) in over.as_object().into_iter().flatten() {
            match value.is_null() {
                true => drop(merged.shift_remove(key)),
                false => drop(merged.insert(key.clone(), value.clone())),
            }
        }
        Value::Object(merged)
    };
    let url = root.join("remote");
    let identity = json!({
        "canonicalKey": "github.com/acme/app",
        "locator": { "source": "git-remote", "remoteName": "origin", "remoteUrl": url },
        "provider": "github", "displayName": "acme/app", "owner": "acme", "name": "app",
    });
    let project = match set.get("project") {
        Some(Value::Null) => None,
        _ => Some((at.to_owned(), identity)),
    };
    let stack = set.get("stack").unwrap_or(&recorded["stack"]).clone();
    let host = Arc::new(Scripted {
        project,
        detail: merged(&recorded["detail"], &set["detail"]),
        activity: recorded["activity"].clone(),
        stack,
    });
    let state = root.join(format!("{name}-state"));
    let worktrees = state.join("worktrees");
    let model = Arc::new(Model {
        answer: recorded["answer"].clone(),
        refuses: set["refuses"].as_str().map(str::to_owned),
        under: worktrees.clone(),
        gate: Semaphore::new(Semaphore::MAX_PERMITS),
        asked: Mutex::default(),
    });
    let store = Store::open(Options::new(StateDir::new(&state)))
        .await
        .unwrap();
    let env = Env {
        clock: Arc::new(ManualClock::at(1_767_323_045_000)),
        uuids: Arc::new(CountingUuids::default()),
    };
    let ours = [
        ("HOME", root.as_os_str().to_owned()),
        ("GIT_CONFIG_GLOBAL", "/dev/null".into()),
        ("GIT_CONFIG_NOSYSTEM", "1".into()),
    ];
    let ours = ours.map(|(name, value)| (name.into(), value));
    let variables = std::env::vars_os().chain(ours).collect();
    let git = GitDriver::new(GitSettings::new(variables), Arc::clone(&env.uuids));
    let stopping = CancellationToken::new();
    let writes = TaskTracker::new();
    let model_of: Arc<dyn ReviewGuideModel> = model.clone();
    let guides = Guides::new(Parts {
        store,
        model: Some(model_of),
        settings: settings(&set["settings"]),
        git,
        env,
        worktrees: worktrees.clone(),
        home: root.to_owned(),
        stopping: stopping.clone(),
        writes: writes.clone(),
    });
    let input = merged(&recorded["reference"], &set["reference"]);
    Case {
        guides,
        host,
        model,
        input,
        workspace,
        worktrees,
        stopping,
        writes,
    }
}

impl Case {
    async fn generate(&self) -> Result<Value, Value> {
        let host: Arc<dyn Host> = self.host.clone();
        self.guides.generate(host, &self.input).await
    }

    async fn get(&self) -> Result<Value, Value> {
        self.guides.get(&*self.host, &self.input).await
    }

    /// Waits for every write, and finds nothing left of its checkout.
    async fn settled(&self) {
        self.writes.close();
        self.writes.wait().await;
        let listed = git(&self.workspace, &["worktree", "list"]);
        assert_eq!(listed.lines().count(), 1, "{listed}");
        let refs = git(&self.workspace, &["for-each-ref", "refs/t3"]);
        assert_eq!(refs, "");
        if let Ok(left) = std::fs::read_dir(&self.worktrees) {
            assert_eq!(left.count(), 0);
        }
    }
}

/// The recorded shape of an answer, its times left out.
fn timeless(answered: Result<Value, Value>) -> Value {
    fn blank(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                for (key, value) in fields {
                    match key.as_str() {
                        "startedAt" | "failedAt" | "generatedAt" => *value = json!("<time>"),
                        _ => blank(value),
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(blank),
            _ => {}
        }
    }
    let mut answered = match answered {
        Ok(ok) => json!({ "ok": ok }),
        Err(error) => json!({ "error": error }),
    };
    blank(&mut answered);
    answered
}

fn world() -> (tempfile::TempDir, Value) {
    // By its own name, as git records a clone's source: a Mac reaches the
    // temporary folder through a link.
    let top = std::env::temp_dir().canonicalize().unwrap();
    let root = tempfile::tempdir_in(top).unwrap();
    let head = remote(root.path());
    let text = RECORDED.replace("<root>", root.path().to_str().unwrap());
    let recorded: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(recorded["head"], head.as_str(), "the commits are the same");
    (root, recorded)
}

#[tokio::test]
async fn each_case_goes_as_upstreams_did() {
    let (root, recorded) = world();
    for each in recorded["cases"].as_array().unwrap() {
        let name = &each["name"];
        let case = case(root.path(), &recorded, each).await;
        let generated = timeless(case.generate().await);
        assert_eq!(generated, each["generated"], "{name}");
        case.settled().await;
        assert_eq!(timeless(case.get().await), each["read"], "{name}");
        let asked = Value::Array(case.model.asked.lock().unwrap().clone());
        assert_eq!(asked, each["asked"], "{name}");
    }
    assert!(!root.path().join("injected").exists());
}

/// Nothing of a guide is one forge's: Bitbucket gives a short hash and has no
/// ref for a pull request, so the head comes with its branch.
#[tokio::test]
async fn a_guide_of_a_bitbucket_pull_request_is_written() {
    let (root, recorded) = world();
    let head = recorded["head"].as_str().unwrap();
    let short = json!({ "provider": "bitbucket", "headSha": &head[..12] });
    let each = json!({ "name": "bitbucket", "set": { "detail": short, "stack": null } });
    let case = case(root.path(), &recorded, &each).await;
    case.generate().await.unwrap();
    case.settled().await;
    let read = case.get().await.unwrap();
    assert_eq!(read["guide"]["headSha"], &head[..12], "{read}");
    assert_eq!(case.model.asked.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_second_ask_finds_the_run_and_a_stopping_server_ends_it() {
    let (root, recorded) = world();
    let first = &recorded["cases"][0];
    let case = case(root.path(), &recorded, first).await;
    let none = case.model.gate.forget_permits(Semaphore::MAX_PERMITS);
    assert_eq!(none, Semaphore::MAX_PERMITS);

    let started = case.generate().await.unwrap();
    let again = case.generate().await.unwrap();
    assert_eq!(again["started"], false);
    assert_eq!(again["run"], started["run"]);
    assert_eq!(case.get().await.unwrap()["run"]["_tag"], "Running");

    case.stopping.cancel();
    case.settled().await;
    let read = case.get().await.unwrap();
    assert_eq!(read["run"], Value::Null);
    assert_eq!(read["guide"], Value::Null);
}

/// Makes every checkout of `feature.txt` in `workspace` run `smudge`, which
/// has to succeed.
fn filtered(workspace: &Path, smudge: &str) {
    git(workspace, &["config", "filter.walled.smudge", smudge]);
    git(workspace, &["config", "filter.walled.required", "true"]);
    std::fs::write(
        workspace.join(".git/info/attributes"),
        "feature.txt filter=walled\n",
    )
    .unwrap();
}

#[tokio::test]
async fn a_checkout_git_could_not_make_costs_no_other_worktree() {
    let (root, recorded) = world();
    let case = case(root.path(), &recorded, &recorded["cases"][0]).await;
    // A worktree of the person's own whose folder is away just now, as on a
    // drive that is not mounted.
    let away = root.path().join("away");
    let at = away.to_str().unwrap();
    git(
        &case.workspace,
        &["worktree", "add", "--quiet", "--detach", at],
    );
    std::fs::rename(&away, root.path().join("unmounted")).unwrap();
    filtered(&case.workspace, "false");

    case.generate().await.unwrap();
    case.writes.close();
    case.writes.wait().await;

    let read = case.get().await.unwrap();
    assert_eq!(read["run"]["_tag"], "Failed", "{read}");
    let listed = git(&case.workspace, &["worktree", "list"]);
    assert_eq!(listed.lines().count(), 2, "{listed}");
    assert!(listed.contains("away"), "{listed}");
}

#[tokio::test]
async fn a_server_stopping_during_the_checkout_leaves_nothing_of_it() {
    let (root, recorded) = world();
    let case = case(root.path(), &recorded, &recorded["cases"][0]).await;
    // Git says through the pipe that it is inside the checkout, and stays.
    let reached = root.path().join("reached");
    let made = Command::new("mkfifo").arg(&reached).status().unwrap();
    assert!(made.success());
    let smudge = format!("echo here > '{}'; sleep 60; cat", reached.display());
    filtered(&case.workspace, &smudge);

    case.generate().await.unwrap();
    let heard = tokio::task::spawn_blocking(move || std::fs::read(reached));
    heard.await.unwrap().unwrap();
    case.stopping.cancel();
    case.settled().await;

    let entries = std::fs::read_dir(case.workspace.join(".git/worktrees"));
    assert_eq!(entries.map(Iterator::count).unwrap_or_default(), 0);
    assert_eq!(case.get().await.unwrap()["run"], Value::Null);
}
