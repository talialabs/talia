//! The parts of the details card: dev servers, automations, tasks, repositories, load, context: made-up data for its pictures.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::attached::{File, Source};
use talia_native_client::browser::stream::Seen;
use talia_native_client::details_card::load;
use talia_native_client::details_card::tasks::{Progress, Step};
use talia_native_client::rewind::Scope;
use talia_native_client::shell::ProjectAction;
use talia_native_client::thread::RunStatus;
use talia_native_client::wire::ContextUsage;
use talia_native_client::{Action, Event, News};

use crate::app::{App, Main, Server};
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("details-servers", |app| servers(app, false)),
    ("details-servers-dark", |app| servers(app, true)),
    ("details-servers-forwarded", |app| forwarded(app, false)),
    ("details-calm", |app| calm(app, false)),
    ("details-calm-dark", |app| calm(app, true)),
    ("details-editors", |app| editors(app, false)),
    ("details-editors-dark", |app| editors(app, true)),
    ("details-long", |app| long(app, false)),
    ("details-long-dark", |app| long(app, true)),
    ("details-waiting", |app| waiting(app, false)),
    ("details-waiting-dark", |app| waiting(app, true)),
    ("details-context", |app| context(app, false)),
    ("details-context-dark", |app| context(app, true)),
    ("details-automations", |app| automations(app, false)),
    ("details-automations-dark", |app| automations(app, true)),
    ("details-load", |app| load(app, false)),
    ("details-load-dark", |app| load(app, true)),
    ("details-no-history", |app| plain(app, false)),
    ("details-no-history-no-project", |app| plain(app, true)),
    ("details-repositories", |app| repositories(app, false)),
    ("details-repositories-add", |app| addable(app, false)),
    ("details-repositories-add-dark", |app| addable(app, true)),
    ("details-repositories-dark", |app| repositories(app, true)),
    ("details-repositories-task", |app| task(app, false)),
    ("details-repositories-task-dark", |app| task(app, true)),
    ("details-tasks", |app| tasks(app, false)),
    ("details-tasks-dark", |app| tasks(app, true)),
    ("details-menu", |app| menu(app, false)),
    ("details-menu-dark", |app| menu(app, true)),
];

/// The number of the newest action that `wanted` knows.
fn last(main: &Main, wanted: impl Fn(&Action) -> Option<u64>) -> Option<u64> {
    let Server::Scripted(actions) = &main.server else {
        return None;
    };
    actions.iter().rev().find_map(wanted)
}

fn follow(main: &Main, method: &str) -> Option<u64> {
    last(main, |action| match action {
        Action::Follow { number, follow } if follow.method == method => Some(*number),
        _ => None,
    })
}

fn told(main: &mut Main, number: u64, value: Value) {
    let seen = Seen::Said(value);
    main.heard(Event::Seen { number, seen });
}

/// The card as most threads have it: where it runs, the branch and its changes, the first action
/// to add, the provider's two limits and how full the context is.
pub fn calm(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.environment = "Laptop".into();
    let window = |id: &str, kind: &str, label: &str, used: u8, length: u32| {
        json!({"id": id, "kind": kind, "label": label, "usedPercent": used,
            "windowDurationMins": length})
    };
    main.set_config(&json!({
        "providers": [{"instanceId": "claudeAgent", "driver": "claudeAgent", "enabled": true,
            "installed": true, "status": "ready", "auth": {"status": "authenticated"},
            "models": [{"slug": "claude-opus-5-5", "name": "Claude Opus 5.5", "isDefault": true}],
            "usageLimits": {"checkedAt": "2026-12-21T11:59:00.000Z", "windows": [
                window("five_hour", "session", "Session", 38, 300),
                window("seven_day", "weekly", "Weekly", 61, 10_080),
            ]}}],
        "settings": {},
    }));
    let usage = json!({"usedTokens": 6_000, "maxTokens": 200_000});
    if let (Some(thread), Ok(usage)) = (
        main.view.thread.as_mut(),
        serde_json::from_value::<ContextUsage>(usage),
    ) {
        Arc::make_mut(thread).context = Some(usage);
    }
}

/// The same on a server whose machine has editors, so that the machine's row opens.
pub fn editors(app: &mut App, dark: bool) {
    calm(app, dark);
    let Some(main) = app.main_mut() else { return };
    let mut config = main.server_config().value().clone();
    config["availableEditors"] = json!(["zed", "file-manager"]);
    main.set_config(&config);
}

/// Names that do not fit their rows.
pub fn long(app: &mut App, dark: bool) {
    editors(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.environment = "The lighthouse keeper's workstation in the tower".into();
    let branch = "feature/the-fog-signal-starts-before-the-lamp-is-lit-4821";
    if let Some(changes) = main.view.changes.as_mut() {
        changes.branch = Some(branch.into());
        (changes.insertions, changes.deletions) = (104_382, 98_114);
    }
    let test = ProjectAction::new(
        "Run the whole suite against the recorded weather of last winter",
        "cargo test --workspace",
        &[],
    );
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.first_mut() {
        Arc::make_mut(row).actions = Arc::new(vec![test.raw]);
    }
}

/// Before the server has said what the folder is.
pub fn waiting(app: &mut App, dark: bool) {
    calm(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.view.changes = None;
    let shell = Arc::make_mut(&mut main.view.shell);
    for row in &mut shell.threads {
        Arc::make_mut(row).branch = None;
    }
}

/// Five servers of the open thread, of which the card lists four, on a server that runs on another
/// machine and lets this session stop them and reach their ports.
pub fn servers(app: &mut App, dark: bool) {
    scenes::actions(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&json!({
        "environment": {"capabilities": {"localServerStop": true, "serverBrowser": true}},
        "settings": {"enablePreviewTunnel": true},
    }));
    let terminal = json!({"threadId": "t1", "terminalId": "default"});
    let agent = json!({"threadId": "t1"});
    let server = |port: u16, pid: u32, process: Value, terminal: &Value, agent: &Value| {
        json!({"host": "localhost", "port": port, "url": format!("http://localhost:{port}/"),
            "processName": process, "pid": pid, "terminal": terminal, "agent": agent})
    };
    let none = Value::Null;
    let listed = [
        server(3000, 4101, json!("node"), &none, &agent),
        server(5173, 4102, json!("vite"), &terminal, &none),
        server(8000, 4103, none.clone(), &none, &agent),
        server(8080, 4104, none.clone(), &terminal, &none),
        server(9000, 4105, json!("caddy"), &none, &agent),
        // Somebody else's.
        server(9100, 4106, json!("node"), &none, &json!({"threadId": "t2"})),
    ];
    if let Some(number) = follow(main, "subscribeDiscoveredLocalServers") {
        let news = News::Values(vec![json!({ "servers": listed })]);
        main.heard(Event::Streamed { number, news });
    }
    allow(main, &["preview:operate", "terminal:operate"]);
    let probed = last(main, |action| match action {
        Action::Forward { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = probed {
        told(main, number, json!({"shares": false}));
    }
}

/// The first of them forwarded to another port of this machine.
pub fn forwarded(app: &mut App, dark: bool) {
    servers(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.forward_port(3000, None);
    let asked = last(main, |action| match action {
        Action::Forward { number, .. } => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        told(main, number, json!({"listening": 3001}));
    }
}

/// A context whose parts the provider says, listed.
pub fn context(app: &mut App, dark: bool) {
    scenes::actions(app, dark);
    let Some(main) = app.main_mut() else { return };
    let kind = |kind: &str, tokens: u64| json!({"kind": kind, "tokens": tokens});
    let usage = json!({"usedTokens": 61_400, "maxTokens": 200_000, "breakdown": [
        kind("system_prompt", 3_200), kind("system_tools", 11_900), kind("t3_tools", 2_100),
        kind("memory_files", 1_700), kind("messages", 42_500)]});
    if let (Some(thread), Ok(usage)) = (
        main.view.thread.as_mut(),
        serde_json::from_value::<ContextUsage>(usage),
    ) {
        Arc::make_mut(thread).context = Some(usage);
    }
    if !main.breakdown_shown() {
        main.toggle_breakdown();
    }
}

/// A thread in a folder without a history: of a project, which may be made a repository, or of
/// none, whose shared scratch folder never may.
pub fn plain(app: &mut App, no_project: bool) {
    scenes::git(app, false);
    let Some(main) = app.main_mut() else { return };
    let project = main.thread_row().map(|row| row.project_id.clone());
    let root = (main.view.shell.projects.iter())
        .find(|one| Some(&one.id) == project.as_ref())
        .map(|one| one.workspace_root.clone());
    let scratch = root.filter(|_| no_project);
    let scratch = scratch.unwrap_or_else(|| "/home/keeper/scratch".to_owned());
    main.set_config(&json!({"scratchWorkspaceRoot": scratch, "settings": {}}));
    main.heard_git(&json!({"_tag": "localUpdated", "local": {"isRepo": false}}));
}

/// Five repositories that the open thread changed, of which the card lists four: one on a branch
/// with a change request, one on the default branch, one detached, one that is none.
pub fn repositories(app: &mut App, dark: bool) {
    scenes::actions(app, dark);
    let Some(main) = app.main_mut() else { return };
    let names = ["api", "docs", "tools", "web", "zebra"];
    if let Some(thread) = main.view.thread.as_mut() {
        let facts = Arc::make_mut(&mut Arc::make_mut(thread).rewind);
        facts.scopes = { names.iter() }
            .map(|name| Scope {
                id: (*name).to_owned(),
                repository_path: Some(format!("/work/{name}")),
                cwd: format!("/work/{name}"),
                label: None,
            })
            .collect();
    }
    main.show_on_card("repositories", true);
    let status = |branch: Value, default: bool, lines: (u64, u64, u64), pr: Value| {
        json!({"_tag": "snapshot",
            "local": {"isRepo": true, "refName": branch, "isDefaultRef": default,
                "hasPrimaryRemote": true, "hasWorkingTreeChanges": lines.0 > 0,
                "sourceControlProvider": {"kind": "github"},
                "workingTree": {"files": [], "fileCount": lines.0, "insertions": lines.1,
                    "deletions": lines.2}},
            "remote": {"hasUpstream": true, "aheadCount": 1, "behindCount": 0, "pr": pr}})
    };
    let request = json!({"state": "open", "number": 41, "title": "Fog",
        "url": "https://github.com/keeper/api/pull/41"});
    let mut none = status(Value::Null, false, (0, 0, 0), Value::Null);
    none["local"]["isRepo"] = false.into();
    let heard = [
        ("api", status("feat/fog".into(), false, (2, 12, 3), request)),
        ("docs", status(Value::Null, false, (0, 0, 0), Value::Null)),
        ("tools", none),
        ("web", status("main".into(), true, (1, 4, 0), Value::Null)),
    ];
    for (name, status) in heard {
        status_of(main, &format!("/work/{name}"), status);
    }
}

/// Answers the newest follow of a folder's status, if there is one.
fn status_of(main: &mut Main, cwd: &str, status: Value) {
    let followed = last(main, |action| match action {
        Action::Follow { number, follow }
            if follow.method == "subscribeVcsStatus" && follow.payload["cwd"] == cwd =>
        {
            Some(*number)
        }
        _ => None,
    });
    if let Some(number) = followed {
        let news = News::Values(vec![status]);
        main.heard(Event::Streamed { number, news });
    }
}

/// Answers the newest call of a method, if there is one.
fn answered(main: &mut Main, method: &str, answer: Value) {
    let asked = last(main, |action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        let answer = Ok(answer);
        main.heard(Event::Answered { number, answer });
    }
}

/// The repositories that can be added, as `workspace.listFolders` says them.
fn tracked() -> Value {
    let folder = |name: &str, state: &str| json!({"name": name, "path": format!("/work/{name}"), "state": state});
    json!({"folders": [folder("api", "git"), folder("lantern", "git"), folder("notes", "plain"),
        folder("quay", "git"), folder("web", "git")]})
}

/// The same thread in a task folder that has worktrees of two repositories, the second of them
/// changed, with the list of those that can be added open.
pub fn task(app: &mut App, dark: bool) {
    repositories(app, dark);
    let Some(main) = app.main_mut() else { return };
    let id = main.thread_row().map(|row| row.id.clone());
    let mut shell = (*main.view.shell).clone();
    for row in &mut shell.threads {
        if Some(&row.id) == id.as_ref() {
            let row = Arc::make_mut(row);
            row.worktree = true;
            row.cwd = "/task/work".to_owned();
        }
    }
    main.view.shell = Arc::new(shell);
    if let Some(thread) = main.view.thread.as_mut() {
        let facts = Arc::make_mut(&mut Arc::make_mut(thread).rewind);
        facts.scopes = vec![Scope {
            id: "web".to_owned(),
            repository_path: Some("/work/web".to_owned()),
            cwd: "/task/web".to_owned(),
            label: None,
        }];
    }
    main.follow_repositories();
    let worktree = |name: &str| {
        json!({"repositoryPath": format!("/work/{name}"), "worktreePath": format!("/task/{name}"),
            "name": name})
    };
    let folder = json!({"root": "/task", "projectRoot": "/work", "projectIsWorktree": false,
        "repositories": [worktree("api"), worktree("web")]});
    answered(
        main,
        "workspace.taskFolder",
        json!({ "taskFolder": folder }),
    );
    allow(main, &["filesystem:read", "source-control:write"]);
    for name in ["api", "web"] {
        let status = json!({"_tag": "snapshot",
            "local": {"isRepo": true, "refName": "task-fog", "isDefaultRef": false,
                "hasPrimaryRemote": true, "hasWorkingTreeChanges": false,
                "workingTree": {"files": [], "fileCount": 0, "insertions": 0, "deletions": 0}},
            "remote": {"hasUpstream": false, "aheadCount": 0, "behindCount": 0, "pr": null}});
        status_of(main, &format!("/task/{name}"), status);
    }
    main.toggle_repository_picker();
    answered(main, "workspace.listFolders", tracked());
}

/// The same thread in a project that tracks folders, with the list of those that can be added
/// open.
pub fn addable(app: &mut App, dark: bool) {
    repositories(app, dark);
    let Some(main) = app.main_mut() else { return };
    let id = main.thread_row().map(|row| row.project_id.clone());
    let mut shell = (*main.view.shell).clone();
    for project in &mut shell.projects {
        if Some(&project.id) == id.as_ref() {
            Arc::make_mut(project).tracks_folders = true;
        }
    }
    main.view.shell = Arc::new(shell);
    main.show_on_card("repositories", true);
    allow(main, &["filesystem:read"]);
    main.toggle_repository_picker();
    answered(main, "workspace.listFolders", tracked());
}

/// Five scheduled tasks that run in the open thread, of which the card lists four.
pub fn automations(app: &mut App, dark: bool) {
    scenes::actions(app, dark);
    let Some(main) = app.main_mut() else { return };
    let task = |id: &str, title: &str, schedule: Value, next: Option<&str>| {
        json!({"id": id, "title": title, "prompt": "p", "enabled": true, "schedule": schedule,
            "projectId": "p1", "threadId": "t1", "nextRunAt": next, "lastRunStatus": "never"})
    };
    let every = |hours: i64| json!({"type": "interval", "everyMs": hours * 3_600_000});
    let mut review = task(
        "review",
        "Review the open changes",
        every(1),
        Some("2026-12-21T12:20:00Z"),
    );
    review["lastRunStatus"] = "succeeded".into();
    let mut triage = task(
        "triage",
        "Triage new issues",
        every(4),
        Some("2026-12-21T15:00:00Z"),
    );
    triage["lastRunStatus"] = "failed".into();
    let mut nightly = task("nightly", "Nightly test run", every(24), None);
    nightly["enabled"] = false.into();
    let deploy = task("deploy", "After a deploy", json!({"type": "webhook"}), None);
    let digest = task(
        "digest",
        "Weekly digest",
        every(168),
        Some("2026-12-25T16:00:00Z"),
    );
    main.set_scheduled(&json!({"timeZone": "Europe/Madrid",
        "tasks": [nightly, digest, deploy, triage, review]}));
    allow(main, &["orchestration:operate"]);
}

/// Answers what the session may do, if that was asked.
pub(crate) fn allow(main: &mut Main, permissions: &[&str]) {
    let asked = last(main, |action| match action {
        Action::Fetch {
            number,
            source: Source::Own(path),
            ..
        } if path == talia_native_client::usage::SESSION => Some(*number),
        _ => None,
    });
    if let Some(number) = asked {
        let session = json!({"authenticated": true, "permissions": permissions});
        let file = Ok(File {
            bytes: session.to_string().into_bytes().into(),
            decoded: None,
        });
        main.heard(Event::Fetched { number, file });
    }
}

/// The load of the server's machine, turned on, where memory runs short and the disk is full.
pub fn load(app: &mut App, dark: bool) {
    scenes::actions(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_config(&json!({
        "hostPressure": {"memory": "elevated", "cpu": "none", "io": "none", "disk": "severe",
            "diskFreeBytes": 2_147_483_648_u64},
    }));
    main.show_on_card("machineLoad", true);
    let asked = last(main, |action| match action {
        Action::Call { number, call } if call.method == load::RESOURCES => Some(*number),
        _ => None,
    });
    let gib = |count: u64| count << 30;
    if let Some(number) = asked {
        let answer = Ok(json!({
            "cpuUtilization": 0.421, "cpuCount": 8,
            "availableMemoryBytes": gib(46), "totalMemoryBytes": gib(64),
            "diskFreeBytes": gib(100), "diskTotalBytes": gib(400),
            "disks": [{"mount": "/", "label": "/", "freeBytes": gib(100),
                "totalBytes": gib(400), "isT3Storage": true, "isWslDrive": false}],
        }));
        main.heard(Event::Answered { number, answer });
    }
}

/// The agent's task list, turned on: one step done, one under way, one to come.
pub fn tasks(app: &mut App, dark: bool) {
    let mut thread = scenes::thread_of(Vec::new(), &[("r1", RunStatus::Running)]);
    let step = |id: &str, text: &str, status, duration_ms| Step {
        id: id.into(),
        text: text.into(),
        status,
        duration_ms,
    };
    thread.tasks = Some(Arc::from([
        step("s1", "Read the logbook", Progress::Completed, Some(42_000)),
        step("s2", "Paint the door", Progress::Running, None),
        step("s3", "Trim the wick", Progress::Pending, None),
    ]));
    scenes::show(app, dark, thread);
    if let Some(main) = app.main_mut() {
        main.show_on_card("tasks", true);
    }
}

/// The menu that chooses what the card shows.
pub fn menu(app: &mut App, dark: bool) {
    servers(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_card_menu(None);
    }
}
