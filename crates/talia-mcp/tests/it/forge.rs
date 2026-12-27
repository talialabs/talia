//! The tools that open, read and change pull requests, against what upstream
//! answered and what it asked GitHub for it
//! (`tests/upstream/TaliaMcpForge.test.ts`), with the real log, engine and
//! pull request service, and a local server in GitHub's place.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::response::Response;
use serde_json::{Value, json};
use talia_app::{Feature, Need, Registry};
use talia_auth::SessionCheck;
use talia_fold::Fold;
use talia_kernel::{
    AgentPullRequest, AgentPullRequestError, AgentPullRequests, Cause, EventSink, OpenedForAgent,
    ProjectFolders, PullRequestActions, PushHooks, UnapprovedPushHooks, Write,
};
use talia_log::LogFeature;
use talia_model::{Event, ProjectId};
use talia_pull_requests::PullRequestsFeature;
use talia_pull_requests::github::Endpoints;
use talia_reads::ReadsFeature;
use talia_shell::ProjectShells;
use talia_store::{Options, StateDir, Store};
use tempfile::TempDir;
use tokio::sync::Notify;

use crate::links::{Projects, said};
use crate::support::{World, fixture, told};
use crate::threads::NoClients;

/// What the fake opener's push hook is approved by.
pub(crate) const HOOKS_DIGEST: &str = "state";

/// GitHub as it was recorded: a request is answered with the reply upstream
/// got for it, and noted.
#[derive(Clone)]
struct GitHub {
    replies: Arc<HashMap<String, Value>>,
    /// The replies of the running call in the order upstream got them, for
    /// what GitHub answers differently once something was written.
    next: Arc<Mutex<HashMap<String, VecDeque<Value>>>>,
    asked: Arc<Mutex<Vec<String>>>,
    unknown: Arc<Mutex<Vec<String>>>,
}

/// What two requests must share to be the same one: a query is known by its
/// name and variables.
fn key(method: &str, path: &str, body: &Value, accept: &str) -> String {
    let body = match body.get("query").and_then(Value::as_str) {
        Some(query) => {
            let named = query
                .trim_start()
                .split(['(', ' ', '{'])
                .filter(|it| !it.is_empty())
                .nth(1)
                .unwrap_or_default();
            // talia asks the redesign's question for the conversation, which
            // names one more variable than the pin's.
            let mut variables = body["variables"].clone();
            if let Some(variables) = variables.as_object_mut() {
                variables.remove("requestEvents");
            }
            json!({ "name": named, "variables": variables })
        }
        None => body.clone(),
    };
    let accept = if accept.ends_with(".diff") || accept.ends_with(".raw+json") {
        accept
    } else {
        ""
    };
    // talia asks for two pull requests of the branch below where upstream asks
    // for one, to refuse when there are two.
    let path = match path.contains("/pulls?state=open&head=") {
        true => path.replace("&per_page=2", "&per_page=1"),
        false => path.to_owned(),
    };
    format!("{method} {path} {} {accept}", folded(&body))
}

/// An answer without the note that says what a merge of a stack took in, which
/// upstream does not write; `merged` is whether the call was one that went
/// through.
fn without_covered(mut said: Value, merged: bool) -> Value {
    let marks = [
        "The merge was asked for these PRs of the stack",
        "Auto-merge was enabled for these PRs of the stack",
    ];
    let text = said.get_mut("text").and_then(Value::as_object_mut);
    let found = text.and_then(|text| {
        let note = text.get("note")?.as_str()?;
        let at = marks.iter().find_map(|mark| note.find(mark))?;
        let before = note[..at].trim_end().to_owned();
        match before.is_empty() {
            true => text.remove("note"),
            false => text.insert("note".to_owned(), before.into()),
        }
    });
    assert_eq!(found.is_some(), merged, "{said}");
    said
}

/// A body as it is compared. The service takes a clone's repository in the
/// lower case of its remote's address, where upstream takes the project's
/// spelling of it, and GitHub reads both the same.
fn folded(body: &Value) -> Value {
    let mut body = sorted(body);
    for part in ["_0_owner", "_0_name"] {
        let lower = body["variables"][part].as_str().map(str::to_lowercase);
        if let Some(lower) = lower {
            body["variables"][part] = json!(lower);
        }
    }
    body
}

/// The same value with the keys of its objects in order.
fn sorted(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let entries = keys.into_iter().map(|key| (key.clone(), sorted(&map[key])));
            Value::Object(entries.collect())
        }
        Value::Array(items) => items.iter().map(sorted).collect(),
        other => other.clone(),
    }
}

/// Whether a request changes something on the host.
fn writes(key: &str) -> bool {
    !key.starts_with("GET ")
        && !key.starts_with("POST /graphql {\"name\":\"Pull")
        && !key.contains("\"name\":\"Viewer")
        && !key.contains("\"name\":\"Review")
        && !key.contains("\"name\":\"Repository")
        && !key.contains("\"name\":\"Label")
        && !key.contains("\"name\":\"Conversation")
}

async fn answer(State(github): State<GitHub>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, 1 << 22).await.unwrap_or_default();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let path = parts.uri.path_and_query().map(ToString::to_string);
    let accept = parts.headers.get("accept").and_then(|it| it.to_str().ok());
    let key = key(
        parts.method.as_str(),
        &path.unwrap_or_default(),
        &body,
        accept.unwrap_or_default(),
    );
    let lock = PoisonError::into_inner;
    github.asked.lock().unwrap_or_else(lock).push(key.clone());
    let queued = {
        let mut next = github.next.lock().unwrap_or_else(PoisonError::into_inner);
        next.get_mut(&key).and_then(|replies| match replies.len() {
            0 | 1 => replies.front().cloned(),
            _ => replies.pop_front(),
        })
    };
    let Some(reply) = queued.or_else(|| github.replies.get(&key).cloned()) else {
        github.unknown.lock().unwrap_or_else(lock).push(key);
        let mut missing = Response::new(Body::from("{\"message\":\"Not Found\"}"));
        *missing.status_mut() = axum::http::StatusCode::NOT_FOUND;
        return missing;
    };
    let text = match &reply["body"] {
        Value::String(text) => text.clone(),
        body => body.to_string(),
    };
    let mut response = Response::new(Body::from(text));
    let status = reply["status"]
        .as_u64()
        .and_then(|it| u16::try_from(it).ok());
    *response.status_mut() =
        axum::http::StatusCode::from_u16(status.unwrap_or(200)).unwrap_or_default();
    response
}

/// Where a project's clone is, as the service asks to read its remotes.
struct Folders(String);

#[async_trait]
impl ProjectFolders for Folders {
    async fn workspace_root(&self, project_id: &ProjectId) -> Result<Option<String>, Cause> {
        Ok((project_id.as_str() == "project:one").then(|| self.0.clone()))
    }
}

/// `createPullRequest` as the recorder's stand-in scripts it, by the title;
/// what it is asked is noted.
#[derive(Default)]
pub(crate) struct Opener(pub(crate) Mutex<Vec<Value>>);

#[async_trait]
impl AgentPullRequests for Opener {
    async fn open_for_agent(
        &self,
        input: AgentPullRequest,
    ) -> Result<OpenedForAgent, AgentPullRequestError> {
        let mut asked = json!({
            "cwd": input.cwd,
            "title": input.title,
            "body": input.body,
            "draft": input.draft,
            "private": input.private,
            "hooks": format!("{:?}", input.hooks),
        });
        asked["head"] = json!(input.head);
        asked["base"] = json!(input.base);
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(asked);
        if input.title == "refused" {
            return Err(AgentPullRequestError::Failed("Git manager failed in createPullRequest: This repository has no local branch x. Nothing was pushed.".to_owned()));
        }
        // Hooks that are edited before the push that was approved: `edited`
        // once, `restless` every time.
        let reported = match (input.title.as_str(), &input.hooks) {
            ("edited", PushHooks::Approved(None)) => Some("first".to_owned()),
            ("edited", PushHooks::Approved(Some(digest))) if digest != "edited" => {
                Some("edited".to_owned())
            }
            ("restless", PushHooks::Approved(digest)) => {
                let last = digest.as_deref().and_then(|it| it.strip_prefix("edit-"));
                let next = last.and_then(|it| it.parse::<u32>().ok()).unwrap_or(0) + 1;
                Some(format!("edit-{next}"))
            }
            _ => None,
        };
        if let Some(digest) = reported {
            return Err(AgentPullRequestError::Unapproved(Box::new(
                UnapprovedPushHooks {
                    branch: "main".to_owned(),
                    files: vec![format!("{}/.git/hooks/pre-push", input.cwd)],
                    commands: Vec::new(),
                    digest,
                },
            )));
        }
        // A repository with a push hook, which runs only once approved.
        let approved = PushHooks::Approved(Some(HOOKS_DIGEST.to_owned()));
        if input.title == "hooked" && input.hooks != approved && input.hooks != PushHooks::Off {
            let file = format!("{}/.git/hooks/pre-push", input.cwd);
            return Err(AgentPullRequestError::Unapproved(Box::new(
                UnapprovedPushHooks {
                    branch: "main".to_owned(),
                    files: vec![file],
                    commands: Vec::new(),
                    digest: HOOKS_DIGEST.to_owned(),
                },
            )));
        }
        let existing = input.title == "existing";
        let number = match input.title.as_str() {
            "existing" => 43,
            "stacked" => 186,
            "branched" => 195,
            _ => 7,
        };
        Ok(OpenedForAgent {
            created: !existing,
            url: (input.title != "unlisted")
                .then(|| format!("https://github.com/Acme/App/pull/{number}")),
            head: input.head.unwrap_or_else(|| "feature/one".to_owned()),
            draft: (input.title != "unlisted" && !existing)
                .then_some(input.draft && input.title != "ready"),
            hooks_skipped: input.title == "hooked" && input.hooks == PushHooks::Off,
            stacked_on: None,
        })
    }
}

/// What upstream asked `createPullRequest` for, in the port's words.
fn opening(recorded: &Value) -> Value {
    let flag = |key: &str| recorded[key] == true;
    json!({
        "cwd": recorded["cwd"],
        "title": recorded["title"],
        "body": recorded["body"],
        "draft": flag("draft"),
        "private": flag("private"),
        "hooks": if recorded.get("pushHooks").is_none() { "Run" } else { "Approved(None)" },
        "head": recorded["headBranch"],
        "base": recorded["baseBranch"],
    })
}

struct Stack {
    opener: Arc<Opener>,
    store: Arc<Store>,
    folders: Arc<Folders>,
    projects: Arc<Projects>,
    environment: Vec<(OsString, OsString)>,
    base: String,
    sink: Mutex<Option<Need<dyn EventSink>>>,
}

impl Feature for Stack {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<Store>(Arc::clone(&self.store));
        app.provides::<dyn ProjectShells>(self.projects.clone());
        app.provides::<dyn ProjectFolders>(self.folders.clone());
        app.provides::<dyn AgentPullRequests>(self.opener.clone());
        app.provides::<dyn SessionCheck>(Arc::new(NoClients));
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        let base = self.base.clone();
        PullRequestsFeature::new(self.environment.clone())
            .with_endpoints(Arc::new(move |_| Endpoints {
                rest: base.clone(),
                graphql: format!("{base}/graphql"),
            }))
            .register(app);
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

/// A server with a recording's threads, over a fake host and opener.
pub(crate) struct Staged {
    pub(crate) world: World,
    pub(crate) opener: Arc<Opener>,
    github: GitHub,
    keys: Vec<String>,
    pub(crate) recorded: Value,
    _directory: TempDir,
}

pub(crate) const CLAUDE_LIMITED: &str = "t-claude-limited";

pub(crate) async fn stage(name: &str) -> Staged {
    let recorded = fixture(name);
    let mut replies = HashMap::new();
    let exchanges = recorded["exchanges"].as_array().unwrap();
    let keys: Vec<String> = exchanges
        .iter()
        .map(|it| {
            let request = &it["request"];
            let text = |key: &str| request[key].as_str().unwrap_or_default();
            let body = folded(&request["body"]);
            let (method, path, accept) = (text("method"), text("path"), text("accept"));
            format!("{method} {path} {body} {accept}")
        })
        .collect();
    for (key, exchange) in keys.iter().zip(exchanges) {
        replies.insert(key.clone(), exchange["reply"].clone());
    }
    let github = GitHub {
        replies: Arc::new(replies),
        next: Arc::default(),
        asked: Arc::default(),
        unknown: Arc::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(answer).with_state(github.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });

    let directory = tempfile::tempdir().unwrap();
    let environment = recorded["environmentId"].as_str().unwrap();
    fs::write(directory.path().join("environment-id"), environment).unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let projects = recorded["projects"].as_object().unwrap().values();
    let projects = projects.map(|it| serde_json::from_value(it.clone()).expect("a project"));
    let home = directory.path().as_os_str().to_owned();
    let clone = directory.path().join("one");
    fs::create_dir(&clone).unwrap();
    for args in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "https://github.com/Acme/App.git"],
    ] {
        let run = Command::new("git").args(args).current_dir(&clone).status();
        assert!(run.unwrap().success());
    }
    let opener = Arc::new(Opener::default());
    let stack = Stack {
        opener: Arc::clone(&opener),
        folders: Arc::new(Folders(clone.display().to_string())),
        store: Arc::new(store.await.unwrap()),
        projects: Arc::new(Projects(projects.collect())),
        environment: vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), home),
            ("GH_TOKEN".into(), "test-token".into()),
        ],
        base,
        sink: Mutex::default(),
    };
    // Its requests for approval are found again by their ids.
    let world = World::stored_with_real_ids(directory.path(), &stack);
    let sink = stack.sink.lock().unwrap().take().unwrap();
    for event in recorded["seed"].as_array().unwrap() {
        let event: Event = serde_json::from_value(event.clone()).unwrap();
        let write = Write {
            events: vec![event],
            ..Write::default()
        };
        sink.get().write(write).await.unwrap();
    }
    // The limited caller again as `CLAUDE_LIMITED`, whose run is Claude's.
    for event in recorded["seed"].as_array().unwrap() {
        let limited = event.to_string();
        if !limited.contains("t-limited") {
            continue;
        }
        let twin = limited
            .replace("t-limited", CLAUDE_LIMITED)
            .replace("\"codex\"", "\"claudeAgent\"")
            .replace("\"seed:", "\"twin:");
        let write = Write {
            events: vec![serde_json::from_str(&twin).unwrap()],
            ..Write::default()
        };
        sink.get().write(write).await.unwrap();
    }

    Staged {
        world,
        opener,
        github,
        keys,
        recorded,
        _directory: directory,
    }
}

/// The calls of a recording, and what is wrong of them.
async fn replay(name: &str, skipped: &[&str]) {
    let Staged {
        world,
        opener,
        github,
        keys,
        recorded,
        _directory,
    } = stage(name).await;
    let exchanges = recorded["exchanges"].as_array().unwrap();
    // As the recorder's settings.
    world.set(json!({ "removeAgentCreditsOnMerge": true }));
    let mut signed_in = HashMap::new();
    let mut wrong = Vec::new();
    for call in recorded["calls"].as_array().unwrap() {
        let label = call["label"].as_str().unwrap();
        let tool = call["tool"].as_str().unwrap();
        if skipped.contains(&label) {
            continue;
        }
        let caller = call["caller"].as_str().unwrap();
        let thread = recorded["callers"][caller]["thread"].as_str().unwrap();
        if !signed_in.contains_key(thread) {
            signed_in.insert(thread.to_owned(), world.sign_in(thread).await);
        }
        let (session, _lease) = &signed_in[thread];
        // What the service holds of a read ages out. That search covers the
        // repository is held for an hour, which upstream's run is within.
        world.clock.advance(Duration::from_secs(120)).await;
        github.asked.lock().unwrap().clear();
        let mut next: HashMap<String, VecDeque<Value>> = HashMap::new();
        for at in call["github"].as_array().unwrap() {
            let at = usize::try_from(at.as_u64().unwrap()).unwrap();
            let reply = exchanges[at]["reply"].clone();
            next.entry(keys[at].clone()).or_default().push_back(reply);
        }
        *github.next.lock().unwrap() = next;
        let params = json!({ "name": tool, "arguments": call["arguments"] });
        let answer = world.ask(session, "tools/call", params);
        tokio::pin!(answer);
        // A merge of a stack that is pending is asked about after a wait.
        let waits = |github: &GitHub| {
            let asked = github.asked.lock().unwrap();
            asked.iter().any(|key| key.starts_with("PUT "))
        };
        let answer = loop {
            let merging = waits(&github);
            tokio::select! {
                biased;
                answer = &mut answer => break answer,
                () = tokio::task::yield_now(), if !merging => {}
                () = world.clock.advance(Duration::from_millis(10)), if merging => {}
            }
        };
        let opened = std::mem::take(&mut *opener.0.lock().unwrap());
        let expected: Vec<Value> = call.get("opening").map(opening).into_iter().collect();
        if opened != expected {
            wrong.push(format!(
                "{tool} {label}: asks to open\n  talia    {opened:?}\n  upstream {expected:?}"
            ));
        }
        let (mut seen, mut expected) = (said(&answer), told(&said(call)));
        // Once a merge was sent, talia says it may be running where upstream
        // calls the answer unreadable.
        if ["an answer that is none", "a wait that has no name"].contains(&label) {
            let text =
                |detail: &str| json!(format!("Pull request operation runAction failed: {detail}"));
            let unreadable = "GitHub returned an unreadable stack operation response.";
            assert_eq!(expected["text"], text(unreadable), "{label}");
            expected["text"] = text(
                "The merge may still be running on GitHub. Check its status there before submitting another request.",
            );
        }
        if tool == "pull_request_merge" && call["arguments"]["stack"] == true {
            seen = without_covered(seen, expected["isError"] != true);
        }
        if seen != expected {
            wrong.push(format!(
                "{tool} {label}:\n  talia    {seen}\n  upstream {expected}"
            ));
        }
        let asked = github.asked.lock().unwrap().clone();
        let mut done: Vec<&String> = asked.iter().filter(|it| writes(it)).collect();
        let upstream = call["github"].as_array().unwrap();
        let mut upstream: Vec<&String> = upstream
            .iter()
            .map(|at| &keys[usize::try_from(at.as_u64().unwrap()).unwrap()])
            .filter(|it| writes(it))
            .collect();
        // Runs are re-run side by side, in no order that means anything.
        if tool == "ci_rerun" {
            done.sort();
            upstream.sort();
        }
        if done != upstream {
            wrong.push(format!(
                "{tool} {label}: writes\n  talia    {done:?}\n  upstream {upstream:?}"
            ));
        }
    }
    let unknown = github.unknown.lock().unwrap().clone();
    assert!(
        wrong.is_empty(),
        "{}\nunanswered: {unknown:#?}",
        wrong.join("\n")
    );
}

#[tokio::test]
async fn pull_requests_are_opened_listed_read_and_changed_as_upstream_does() {
    // A project on no forge is listed the pull request tools here, where
    // upstream hides them.
    let skipped = ["without a remote", "without a remote by number"];
    replay("wire/forge-tools.json", &skipped).await;
}

/// Native stacks: what is pinned, in which order, what stops a merge and that
/// nothing is sent twice.
#[tokio::test]
async fn a_stack_of_pull_requests_is_linked_and_merged_as_upstream_does() {
    replay("wire/forge-stack.json", &[]).await;
}

/// GitHub for one merge of a stack, which holds its answer until it is let go.
#[derive(Clone, Default)]
struct Slow {
    arrived: Arc<Notify>,
    release: Arc<Notify>,
    released: Arc<AtomicBool>,
    read_after: Arc<Notify>,
}

async fn slowly(State(github): State<Slow>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, 1 << 22).await.unwrap_or_default();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    if github.released.load(Ordering::SeqCst) {
        github.read_after.notify_one();
    }
    let query = body["query"].as_str().unwrap_or_default();
    let reply = if parts.method == axum::http::Method::PUT {
        github.arrived.notify_one();
        github.release.notified().await;
        github.released.store(true, Ordering::SeqCst);
        json!({ "status": "merged", "details": {} })
    } else if parts.uri.path().ends_with("/stacks") {
        let layer = |number: u64| {
            json!({
                "number": number,
                "state": "open",
                "head": { "ref": format!("feature/{number}"), "sha": "1".repeat(40) },
            })
        };
        json!([{
            "number": 3,
            "url": "https://api.github.com/repos/Acme/App/stacks/3",
            "base": { "ref": "main" },
            "pull_requests": [layer(6), layer(7)],
        }])
    } else if query.contains("PullRequestBaseMergeRules") {
        json!({ "data": { "repository": {
            "mergeCommitAllowed": true,
            "squashMergeAllowed": true,
            "rebaseMergeAllowed": true,
            "ref": null,
        }}})
    } else {
        json!({ "data": { "repository": {
            "viewerPermission": "WRITE",
            "autoMergeAllowed": true,
            "pullRequest": {
                "id": "PR_7",
                "viewerCanUpdate": true,
                "headRepository": { "viewerPermission": "WRITE" },
            },
        }}})
    };
    Response::new(Body::from(reply.to_string()))
}

#[tokio::test]
async fn a_merge_is_followed_through_when_its_caller_gives_up() {
    let github = Slow::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(slowly).with_state(github.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });

    let directory = tempfile::tempdir().unwrap();
    let recorded = fixture("wire/forge-stack.json");
    let environment = recorded["environmentId"].as_str().unwrap();
    fs::write(directory.path().join("environment-id"), environment).unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let projects = recorded["projects"].as_object().unwrap().values();
    let projects = projects.map(|it| serde_json::from_value(it.clone()).expect("a project"));
    let clone = directory.path().join("one");
    fs::create_dir(&clone).unwrap();
    for args in [
        &["init", "-q"][..],
        &["remote", "add", "origin", "https://github.com/Acme/App.git"],
    ] {
        let run = Command::new("git").args(args).current_dir(&clone).status();
        assert!(run.unwrap().success());
    }
    let stack = Stack {
        opener: Arc::default(),
        folders: Arc::new(Folders(clone.display().to_string())),
        store: Arc::new(store.await.unwrap()),
        projects: Arc::new(Projects(projects.collect())),
        environment: vec![
            ("PATH".into(), "/usr/bin:/bin".into()),
            ("HOME".into(), directory.path().as_os_str().to_owned()),
            ("GH_TOKEN".into(), "test-token".into()),
        ],
        base,
        sink: Mutex::default(),
    };
    let world = World::stored(directory.path(), &stack);
    let head = |number: u64| json!({ "number": number, "headSha": "1".repeat(40) });
    let merge = json!({
        "projectId": "project:one",
        "host": "github.com",
        "repository": "Acme/App",
        "number": 7,
        "action": "merge",
        "stackNumber": 3,
        "expectedStackHeads": [head(6), head(7)],
    });
    // The call is dropped while GitHub holds the merge.
    tokio::select! {
        answer = world.rpc("pullRequests.runAction", merge) => {
            panic!("answered before GitHub did: {answer:?}");
        }
        () = github.arrived.notified() => {}
    }
    github.release.notify_one();
    // Only a call that goes on reads what was merged. The limit is reached by a
    // failing test alone.
    let limit = Duration::from_secs(60);
    let read = tokio::time::timeout(limit, github.read_after.notified()).await;
    assert!(read.is_ok(), "the merge was not followed through");
}

/// Pull requests of a host where a merge lands the layers below on its own,
/// or of one with stacks, which note what they are asked.
#[derive(Default)]
struct Lands {
    /// The stack of the host that has stacks.
    stack: Option<Value>,
    asked: Mutex<Vec<(String, Value)>>,
}

#[async_trait]
impl PullRequestActions for Lands {
    async fn pull_requests(&self, method: &str, input: Value) -> Result<Value, Value> {
        let answer = match method {
            "mergeLandsStack" => json!(self.stack.is_none()),
            "freshStack" if self.stack.is_some() => self.stack.clone().unwrap(),
            "runAction" => Value::Null,
            "summary" => json!({ "state": "merged" }),
            other => panic!("not asked of such a merge: {other}"),
        };
        self.asked.lock().unwrap().push((method.to_owned(), input));
        Ok(answer)
    }
}

struct Landing {
    projects: Arc<Projects>,
    lands: Arc<Lands>,
    store: Arc<Store>,
    sink: Mutex<Option<Need<dyn EventSink>>>,
}

impl Feature for Landing {
    fn name(&self) -> &'static str {
        "stack"
    }
    fn register(&self, app: &mut Registry) {
        app.provides::<dyn ProjectShells>(self.projects.clone());
        app.provides::<dyn PullRequestActions>(self.lands.clone());
        app.provides::<Store>(Arc::clone(&self.store));
        LogFeature.register(app);
        ReadsFeature.register(app);
        Fold.register(app);
        talia_engine::EngineFeature.register(app);
        *self.sink.lock().unwrap() = Some(app.needs());
    }
}

/// The `runAction` sent when the agent of a thread merges PR #4 of `acme/app`
/// with `stack`, in a project cloned from `remote`.
async fn stacked_merge(provider: &str, host: &str, remote: &str, lands: Lands) -> (Value, Value) {
    let project = serde_json::from_value(json!({
        "id": "project:one",
        "title": "app",
        "workspaceRoot": "/work/app",
        "repositoryIdentity": {
            "canonicalKey": format!("{host}/acme/app"),
            "locator": {
                "source": "git-remote",
                "remoteName": "origin",
                "remoteUrl": remote,
            },
            "provider": provider,
            "owner": "acme",
            "name": "app",
            "displayName": "acme/app",
        },
        "defaultModelSelection": null,
        "scripts": [],
        "createdAt": "2026-01-01T00:00:00.000Z",
        "updatedAt": "2026-01-01T00:00:00.000Z",
    }))
    .expect("a project");
    let lands = Arc::new(lands);
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(Options::new(StateDir::new(directory.path())));
    let landing = Landing {
        projects: Arc::new(Projects(vec![project])),
        lands: Arc::clone(&lands),
        store: Arc::new(store.await.unwrap()),
        sink: Mutex::default(),
    };
    let world = World::stored(directory.path(), &landing);
    let sink = landing.sink.lock().unwrap().take().unwrap();
    for seed in fixture("wire/link-tools.json")["seed"].as_array().unwrap() {
        let mut seed = seed.clone();
        // A number alone names no address on this host: the thread holds one.
        if seed["type"] == "thread.created" && seed["threadId"] == "t-full" {
            seed["payload"]["pullRequests"] = json!([{
                "host": "source.tanstack.com",
                "repository": "acme/app",
                "number": 4,
                "url": "https://source.tanstack.com/@acme/app/pull/4",
                "source": "agent",
                "linkedAt": "2026-01-01T00:00:00.000Z",
                "snapshot": null,
                "stack": null,
            }]);
        }
        let event: Event = serde_json::from_value(seed).unwrap();
        let write = Write {
            events: vec![event],
            ..Write::default()
        };
        sink.get().write(write).await.unwrap();
    }
    let agent = world.sign_in("t-full").await;

    let arguments = json!({
        "number": 4,
        "repository": "acme/app",
        "stack": true,
        "expectedHeadSha": "b".repeat(40),
    });
    let call = json!({ "name": "pull_request_merge", "arguments": arguments });
    let answer = world.ask(&agent.0, "tools/call", call).await;

    let asked = lands.asked.lock().unwrap();
    let merge = asked.iter().find(|(method, _)| method == "runAction");
    let (_, merge) = merge.unwrap_or_else(|| panic!("no merge: {}", said(&answer)));
    assert_eq!(merge["action"], "merge");
    (merge.clone(), said(&answer))
}

#[tokio::test]
async fn a_merge_that_lands_the_layers_below_is_sent_without_a_stack() {
    let remote = "https://source.tanstack.com/@acme/app.git";
    let host = "source.tanstack.com";
    let (merge, _) = stacked_merge("tanstack-source", host, remote, Lands::default()).await;
    assert!(merge["stackNumber"].is_null(), "{merge}");
    assert!(merge["expectedStackHeads"].is_null(), "{merge}");
}

/// GitHub's stack with a draft in it is refused unsent (`wire/forge-stack.json`);
/// `GitCafe`'s is sent, for it to decide.
#[tokio::test]
async fn a_gitcafe_stack_with_a_draft_below_is_sent() {
    let layer = |number: u64, draft: bool, head: &str| json!({ "number": number, "state": "open", "isDraft": draft, "headSha": head.repeat(40) });
    let lands = Lands {
        stack: Some(json!({
            "number": 3,
            "layers": [layer(3, true, "a"), layer(4, false, "b")],
        })),
        ..Lands::default()
    };
    let remote = "https://git.cafe/acme/app.git";
    let (merge, answer) = stacked_merge("gitcafe", "git.cafe", remote, lands).await;
    assert_eq!(merge["stackNumber"], 3, "{merge}");
    let head = |number: u64, head: &str| json!({ "number": number, "headSha": head.repeat(40) });
    let heads = json!([head(3, "a"), head(4, "b")]);
    assert_eq!(merge["expectedStackHeads"], heads, "{merge}");
    let note = answer["text"]["note"].as_str().unwrap();
    let layers = format!(
        "#3 (draft) at {}, #4 at {}.",
        "a".repeat(40),
        "b".repeat(40)
    );
    assert!(note.contains(&layers), "{note}");
}
