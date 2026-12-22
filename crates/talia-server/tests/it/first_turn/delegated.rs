//! An agent hands work to another: `claude` calls `delegate_task` on the
//! server's own `/mcp`, a child thread runs, and the parent hears of its result.

use super::worktree::{git, make_repository, nested_repositories};
use super::*;

/// The last stored form of the records of one kind of event, in order of their
/// first.
pub(super) fn records(stored: &Stored, kinds: &[&str]) -> Vec<Value> {
    let mut found: Vec<Value> = Vec::new();
    for (kind, payload) in &stored.events {
        if !kinds.contains(&kind.as_str()) {
            continue;
        }
        match found.iter_mut().find(|known| known["id"] == payload["id"]) {
            Some(known) => *known = payload.clone(),
            None => found.push(payload.clone()),
        }
    }
    found
}

pub(super) fn runs_of(stored: &Stored, thread: &str) -> Vec<Value> {
    let mut runs = records(stored, &["run.created", "run.updated"]);
    runs.retain(|run| run["threadId"] == thread);
    runs
}

fn the_task(stored: &Stored) -> Value {
    let mut tasks = records(stored, &["subagent.updated"]);
    assert_eq!(tasks.len(), 1, "{tasks:?}");
    tasks.remove(0)
}

/// Waits until nothing more is to come of the thread's last run.
async fn quiet(path: &mut Steps<'_>, watch: &mut Watch<'_>) {
    let runs = runs_of(&Stored::read(path.home), THREAD);
    let last = runs.last().expect("a run")["id"].as_str().expect("an id");
    watch.ended(&mut path.client, last).await;
    watch.captured(&mut path.client, last).await;
}

/// The last text of each message of the agent, in order.
pub(super) fn said(items: &[Value]) -> Vec<String> {
    let mut texts: Vec<(&Value, &str)> = Vec::new();
    for item in items {
        let payload = &item["event"]["payload"];
        if payload["type"] != "assistant_message" {
            continue;
        }
        let text = payload["text"].as_str().unwrap_or_default();
        match texts.iter_mut().find(|(id, _)| *id == &payload["id"]) {
            Some(known) => known.1 = text,
            None => texts.push((&payload["id"], text)),
        }
    }
    texts.into_iter().map(|(_, text)| text.to_owned()).collect()
}

#[tokio::test]
async fn a_delegated_task_wakes_the_thread_that_asked() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let first = path.send("first", "delegate Count the files").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let answers = said(&watch.items);
    assert!(
        answers[0].starts_with("delegate_task returned: {"),
        "{answers:?}"
    );

    // The result starts a turn of its own, or is read in the one that runs.
    watch
        .until(&mut path.client, "answer to the result", |items| {
            said(items).len() == 2
        })
        .await;
    let stored = Stored::read(&home);
    let [_, woken] = &runs_of(&stored, THREAD)[..] else {
        panic!("two runs of the parent:\n{}", path.trouble());
    };
    let woken = woken["id"].as_str().expect("an id").to_owned();
    let end = watch.ended(&mut path.client, &woken).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let answers = said(&watch.items);
    assert!(
        answers[1].contains("Delegated task [completed]")
            && answers[1].ends_with("Count the files"),
        "{answers:?}"
    );

    watch
        .until(&mut path.client, "delivered result", |items| {
            items
                .iter()
                .any(|item| item["event"]["payload"]["completionDelivery"]["state"] == "delivered")
        })
        .await;

    quiet(&mut path, &mut watch).await;
    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let stored = Stored::read(&home);
    let task = the_task(&stored);
    assert_eq!(task["status"], "completed", "{task}");
    let result = task["result"].as_str().unwrap_or_default();
    assert!(result.ends_with("Count the files"), "{task}");
    let child = task["childThreadId"].as_str().expect("a child");
    let runs = runs_of(&stored, child);
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0]["status"], "completed");
    let problems = stored.problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

#[tokio::test]
async fn a_call_that_waits_returns_the_result_of_the_task() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;

    let first = path.send("first", "ask Count the files").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let answers = said(&watch.items);
    let result = answers[0].strip_prefix("delegate_task returned: ");
    let result = talia_json::parse(result.expect("a result")).expect("JSON");
    assert_eq!(result["status"], "completed", "{result}");
    let summary = result["summary"].as_str().unwrap_or_default();
    assert!(summary.ends_with("Count the files"), "{result}");

    quiet(&mut path, &mut watch).await;
    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let stored = Stored::read(&home);
    assert_eq!(the_task(&stored)["status"], "completed");
    // The parent has the result already.
    assert_eq!(runs_of(&stored, THREAD).len(), 1);
    let problems = stored.problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// The web app shows the child as a thread of its own, and a person writes
/// there after it has answered.
#[tokio::test]
async fn a_message_to_a_finished_child_wakes_the_parent_again() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    path.send("first", "ask Count the files").await;
    let delivered = |tasks: usize| {
        move |items: &[Value]| {
            let mut found: Vec<&Value> = Vec::new();
            for item in items {
                let payload = &item["event"]["payload"];
                let state = &payload["completionDelivery"]["state"];
                let is_over = state == "delivered" || state == "acknowledged";
                if is_over && !found.contains(&&payload["id"]) {
                    found.push(&payload["id"]);
                }
            }
            found.len() == tasks
        }
    };
    watch
        .until(&mut path.client, "first result", delivered(1))
        .await;

    let child = the_task(&Stored::read(&home))["childThreadId"].clone();
    path.dispatch(json!({
        "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
        "commandId": "command-more", "threadId": child, "messageId": "message-more",
        "text": "And the folders", "attachments": [],
        "dispatchMode": {"type": "start_immediately"},
    }))
    .await;
    watch
        .until(&mut path.client, "second result", |items| {
            delivered(2)(items) && said(items).len() == 2
        })
        .await;
    let answers = said(&watch.items);
    assert_eq!(answers.len(), 2, "{answers:?}");
    assert!(
        answers[1].contains("Delegated task \"Count the files\" [completed]")
            && answers[1].contains("You said: And the folders"),
        "{answers:?}"
    );

    quiet(&mut path, &mut watch).await;
    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// `isolation: "worktree"`, as agents ask for it for work beside their own.
#[tokio::test]
async fn a_delegated_task_works_in_a_worktree_of_its_own() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let project = home.project();
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    // The launch notes that the project's folder is on `main`.
    path.launch("first", "branch off write child.txt").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    watch
        .until(&mut path.client, "answer to the result", |items| {
            said(items).len() == 2
        })
        .await;
    let answers = said(&watch.items);
    assert!(answers[1].contains("[completed]"), "{answers:?}");

    quiet(&mut path, &mut watch).await;
    let log = server.log.clone();
    let stored = Stored::read(&home);
    let task = the_task(&stored);
    let mut threads = stored.events.iter().rev().map(|(_, payload)| payload);
    let child =
        threads.find(|it| it["id"] == task["childThreadId"] && !it["worktreePath"].is_null());
    let child = child.unwrap_or_else(|| panic!("no worktree:\n{}", path.trouble()));
    let folder = Path::new(child["worktreePath"].as_str().expect("a path"));
    assert!(folder.starts_with(home.base_dir().join("worktrees")));
    let branch = child["branch"].as_str().expect("a branch");
    assert_eq!(git(folder, &["branch", "--show-current"]), branch);
    let asked = { stored.events.iter() }
        .find(|(kind, run)| kind == "run.created" && run["threadId"] == task["childThreadId"]);
    let (_, asked) = asked.expect("the child's run");
    assert_eq!(asked["workspacePreparation"]["baseRef"], "main", "{asked}");
    let head = |folder: &Path| git(folder, &["rev-parse", "HEAD"]);
    assert_eq!(head(folder), head(&project));
    assert!(folder.join("child.txt").exists());
    assert!(!project.join("child.txt").exists());

    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// The agent cannot name repositories, and by default a worktree takes none of
/// more than eight.
#[tokio::test]
async fn a_delegated_task_takes_all_the_projects_repositories() {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    nested_repositories(&home, 9);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    path.launch("first", "branch off write child.txt").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    watch
        .until(&mut path.client, "answer to the result", |items| {
            said(items).len() == 2
        })
        .await;
    quiet(&mut path, &mut watch).await;
    let stored = Stored::read(&home);
    let task = the_task(&stored);
    let mut threads = stored.events.iter().rev().map(|(_, payload)| payload);
    let child =
        threads.find(|it| it["id"] == task["childThreadId"] && !it["worktreePath"].is_null());
    let child = child.unwrap_or_else(|| panic!("no worktree:\n{}", path.trouble()));
    let folder = Path::new(child["worktreePath"].as_str().expect("a path"));
    assert!(folder.join("r9/.git").is_file(), "{folder:?}");

    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}

/// Whether the project's setup script ran in the worktree of a task whose
/// parent runs in `mode`.
async fn sets_up_for_a_parent_in(mode: &str) -> bool {
    let home = Home::new();
    use_fake_claude(&home);
    make_repository(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    let project = path.client.call::<ProjectsMutateRpc>(json!({
        "type": "project.create", "commandId": "command-project",
        "projectId": PROJECT, "title": "A project",
        "workspaceRoot": home.project().display().to_string(),
        "scripts": [{
            "id": "setup", "name": "Set up", "command": "echo ran > setup.txt",
            "icon": "configure", "runOnWorktreeCreate": true, "async": false,
        }],
    }));
    assert!(project.await.is_some(), "{}", path.trouble());
    let root = json!({"type": "root"});
    let mut input = launch_input("first", "branch off write child.txt", root);
    input["runtimeMode"] = mode.into();
    let launched = path.client.call::<OrchestrationLaunchThreadRpc>(input);
    assert!(launched.await.is_some(), "{}", path.trouble());
    let mut watch = Watch::open(&home, &mut path.client).await;
    watch
        .until(&mut path.client, "answer to the result", |items| {
            said(items).len() == 2
        })
        .await;
    quiet(&mut path, &mut watch).await;
    drop(path);
    server.stop().await;
    let stored = Stored::read(&home);
    let task = the_task(&stored);
    let mut threads = stored.events.iter().rev().map(|(_, payload)| payload);
    let child =
        threads.find(|it| it["id"] == task["childThreadId"] && !it["worktreePath"].is_null());
    let child = child.expect("a child in a worktree");
    let folder = Path::new(child["worktreePath"].as_str().expect("a path"));
    assert!(folder.join("child.txt").exists());
    folder.join("setup.txt").exists()
}

/// Below full access an agent's own commands wait for a person, so it must not
/// get the project's to run by asking for a worktree.
#[tokio::test]
async fn a_task_is_set_up_only_for_an_agent_in_full_access() {
    assert!(sets_up_for_a_parent_in("full-access").await);
    assert!(!sets_up_for_a_parent_in("auto-accept-edits").await);
}

#[tokio::test]
async fn a_task_gets_no_worktree_without_a_repository() {
    let home = Home::new();
    use_fake_claude(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let first = path.send("first", "branch off write child.txt").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let answers = said(&watch.items);
    let why =
        r#"is not a Git repository. Use isolation \"shared\" to work in the parent's folder."#;
    assert!(answers[0].contains(why), "{answers:?}");
    drop(path);
    server.stop().await;
    let stored = Stored::read(&home);
    assert!(records(&stored, &["subagent.updated"]).is_empty());
}
