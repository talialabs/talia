//! Two Claude accounts: instances of the same driver, each with a config folder
//! of its own.

use std::os::unix::fs::PermissionsExt as _;

use talia_contracts_rpc::{ServerRefreshProvidersRpc, ServerUpdateSettingsRpc};

use super::*;

const MODEL: &str = "claude-sonnet-4-6";

/// `work` and `home`, each with its folder and a variable that names it.
pub(super) fn use_two_accounts(home: &Home) {
    use_accounts(home, |name| config_folder(home, name));
}

fn use_accounts(home: &Home, folder: impl Fn(&str) -> PathBuf) {
    std::fs::create_dir_all(home.state_dir()).expect("a folder");
    let account = |name: &str| {
        json!({
            "driver": "claudeAgent", "enabled": true, "displayName": format!("Claude ({name})"),
            "environment": [{"name": "ACCOUNT", "value": name, "sensitive": false}],
            "config": {
                "binaryPath": env!("CARGO_BIN_EXE_fake-claude"),
                "homePath": folder(name).display().to_string(),
            },
        })
    };
    let settings = json!({"providerInstances": {
        "claudeAgent": {"driver": "claudeAgent", "enabled": false},
        "claude_work": account("work"),
        "claude_home": account("home"),
    }});
    let path = home.state_dir().join("settings.json");
    std::fs::write(path, talia_json::stringify(&settings)).expect("the settings");
}

pub(super) fn config_folder(home: &Home, account: &str) -> PathBuf {
    home.path().join(format!("claude-{account}"))
}

/// What the scripted `claude` was started with, for sessions in this folder.
fn sessions(home: &Home, account: &str) -> Vec<Value> {
    let path = config_folder(home, account).join("sessions.jsonl");
    let lines = std::fs::read_to_string(path).unwrap_or_default();
    let lines = lines.lines();
    lines
        .map(|line| talia_json::parse(line).expect("JSON"))
        .collect()
}

impl Steps<'_> {
    pub(super) async fn create_on(&mut self, thread: &str, instance: &str) {
        self.dispatch(json!({
            "type": "thread.create", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command-create-{thread}"), "threadId": thread,
            "projectId": PROJECT, "title": "A thread",
            "modelSelection": {"instanceId": instance, "model": MODEL},
            "runtimeMode": "full-access", "interactionMode": "default",
            "branch": null, "worktreePath": null,
        }))
        .await;
    }

    /// With `instance` the message is sent with the picker on that instance.
    pub(super) async fn say(
        &mut self,
        thread: &str,
        name: &str,
        instance: Option<&str>,
        mode: &str,
    ) -> String {
        let mut command = json!({
            "type": "message.dispatch", "createdBy": "user", "creationSource": "web",
            "commandId": format!("command-{name}"), "threadId": thread,
            "messageId": format!("message-{name}"), "text": format!("The {name} message"),
            "attachments": [], "dispatchMode": {"type": mode},
        });
        if let Some(instance) = instance {
            command["modelSelection"] = json!({"instanceId": instance, "model": MODEL});
        }
        self.dispatch(command).await;
        self.run_of(name)
    }
}

#[tokio::test]
async fn each_account_is_offered_and_runs_with_its_own_folder() {
    let home = Home::new();
    use_two_accounts(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };

    // What the model picker is made from.
    let listed = path
        .client
        .call::<ServerRefreshProvidersRpc>(json!({}))
        .await;
    let listed = serde_json::to_value(listed.expect("the providers")).expect("JSON");
    let found = |id: &str| {
        let mut all = listed["providers"].as_array().expect("a list").iter();
        all.find(|one| one["instanceId"] == id)
            .unwrap_or_else(|| panic!("no {id} in {listed}"))
    };
    for name in ["work", "home"] {
        let one = found(&format!("claude_{name}"));
        assert_eq!(one["driver"], "claudeAgent");
        assert_eq!(one["displayName"], format!("Claude ({name})"));
        assert_eq!(
            (&one["enabled"], &one["installed"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(one["status"], "ready", "{one}");
        let mut models = one["models"].as_array().expect("models").iter();
        assert!(models.any(|model| model["slug"] == MODEL), "{one}");
        let folder = config_folder(&home, name);
        // The folder does not exist yet, so its path is taken as it is.
        assert_eq!(
            one["continuation"]["groupKey"],
            format!("claude:home:{}", folder.display())
        );
    }

    path.create_project().await;
    for name in ["work", "home"] {
        let thread = format!("thread-{name}");
        path.create_on(&thread, &format!("claude_{name}")).await;
        let mut watch = Watch::open_thread(&home, &mut path.client, &thread).await;
        let run = path.say(&thread, name, None, "start_immediately").await;
        let end = watch.ended(&mut path.client, &run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }
    for name in ["work", "home"] {
        let started = sessions(&home, name);
        assert_eq!(started.len(), 1, "{started:?}");
        assert_eq!(started[0]["account"], name);
        assert!(config_folder(&home, name).join("projects").is_dir());
    }
    assert!(!home.path().join("home/.claude/projects").exists());

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// The words that the agent knows of, per session file of this account. What
/// was taken back is still in the file, beside the line that its end follows.
pub(super) fn told(home: &Home, account: &str) -> Vec<Vec<String>> {
    let projects = config_folder(home, account).join("projects");
    let mut files = Vec::new();
    for folder in std::fs::read_dir(projects).into_iter().flatten().flatten() {
        let inside = std::fs::read_dir(folder.path()).expect("a folder");
        files.extend(inside.flatten().map(|file| file.path()));
    }
    files.retain(|file| file.extension().is_some_and(|kind| kind == "jsonl"));
    let prompts = |file: &PathBuf| {
        let text = std::fs::read_to_string(file).expect("a transcript");
        let lines = text.lines();
        let lines: Vec<Value> = lines
            .map(|line| talia_json::parse(line).expect("JSON"))
            .filter(|line| line["message"].is_object())
            .collect();
        let mut known = Vec::new();
        let mut next = lines.last();
        while let Some(line) = next {
            known.push(line);
            let parent = &line["parentUuid"];
            next = lines.iter().find(|line| line["uuid"] == *parent);
        }
        let users = known.into_iter().rev();
        let users = users.filter(|line| line["type"] == "user");
        let content = users.map(|line| match &line["message"]["content"] {
            Value::String(text) => text.clone(),
            blocks => talia_json::stringify(blocks),
        });
        content.collect()
    };
    files.iter().map(prompts).collect()
}

/// The handoff items of the thread, as the timeline shows them.
pub(super) fn handoffs(home: &Home) -> Vec<Value> {
    let stored = Stored::read(home).events.into_iter();
    let items = stored.filter(|(kind, _)| kind == "turn-item.updated");
    items
        .map(|(_, item)| item)
        .filter(|item| item["type"] == "handoff")
        .collect()
}

pub(super) fn has(text: &str, wanted: &[&str], unwanted: &[&str]) {
    for part in wanted {
        assert!(text.contains(part), "no {part:?} in {text}");
    }
    for part in unwanted {
        assert!(!text.contains(part), "{part:?} in {text}");
    }
}

#[tokio::test]
async fn a_thread_moves_to_another_account_and_back() {
    let home = Home::new();
    use_two_accounts(&home);
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    path.create_on(THREAD, "claude_work").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let turns = [
        ("first", None),
        ("second", Some("claude_home")),
        ("third", None),
        ("fourth", Some("claude_work")),
        ("fifth", Some("claude_home")),
    ];
    for (name, instance) in turns {
        let run = path.say(THREAD, name, instance, "start_immediately").await;
        let end = watch.ended(&mut path.client, &run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }

    // One native conversation for each account, which each return resumes.
    let work = told(&home, "work");
    let own = told(&home, "home");
    assert_eq!((work.len(), own.len()), (1, 1), "{work:?} {own:?}");
    let (work, own) = (&work[0], &own[0]);
    assert_eq!((work.len(), own.len()), (2, 3), "{work:?} {own:?}");
    has(&work[0], &["The first message"], &["Context handoff"]);
    let history = ["Context handoff (full_thread_summary)", "The first message"];
    has(&own[0], &history, &[]);
    has(
        &own[0],
        &["You said: The first message", "The second message"],
        &[],
    );
    has(&own[1], &["The third message"], &["Context handoff"]);
    // Back again, an account hears only what the other one did meanwhile.
    let since = "Context handoff (delta_since_target_last_seen)";
    let meanwhile = [
        "You said: The second message",
        "You said: The third message",
    ];
    has(
        &work[1],
        &[since, "The fourth message"],
        &["The first message"],
    );
    has(&work[1], &meanwhile, &[]);
    has(
        &own[2],
        &[since, "The fifth message"],
        &["The third message"],
    );
    has(&own[2], &["You said: The fourth message"], &[]);

    let shown = handoffs(&home);
    let shown = shown.iter().map(|item| {
        let from = item["fromProviderInstanceIds"][0].as_str();
        let to = item["toProviderInstanceId"].as_str();
        (from.expect("an instance"), to.expect("an instance"))
    });
    let moves = [
        ("claude_work", "claude_home"),
        ("claude_home", "claude_work"),
        ("claude_work", "claude_home"),
    ];
    assert_eq!(shown.collect::<Vec<_>>(), moves);

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// Accounts that keep their conversations in one folder continue each other's.
#[tokio::test]
async fn accounts_with_one_folder_share_the_conversation() {
    let home = Home::new();
    use_accounts(&home, |_| config_folder(&home, "shared"));
    let server = Server::start(&home).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    path.create_on(THREAD, "claude_work").await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    for (name, instance) in [("first", None), ("second", Some("claude_home"))] {
        let run = path.say(THREAD, name, instance, "start_immediately").await;
        let end = watch.ended(&mut path.client, &run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }
    let told = told(&home, "shared");
    assert_eq!(told.len(), 1, "{told:?}");
    has(
        &told[0].join("\n"),
        &["The first", "The second"],
        &["handoff"],
    );
    let accounts = sessions(&home, "shared").into_iter();
    let accounts: Vec<Value> = accounts.map(|session| session["account"].clone()).collect();
    assert_eq!(accounts, ["work", "home"]);
    assert_eq!(handoffs(&home), Vec::<Value>::new());

    let log = server.log.clone();
    drop(path);
    server.stop().await;
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
    let problems = Stored::read(&home).problems(&log.text());
    assert_eq!(problems, Vec::<String>::new(), "{}", log.text());
}

/// A GitHub host that no request can reach.
const HOST: &str = "talia-test.ghe.com";

/// A `gh` with the login `work` of [`HOST`] beside the one it is signed in as.
const GH: &str = r#"#!/bin/sh
case "$*" in
  "auth token --hostname talia-test.ghe.com --user work") echo token-of-work ;;
  "auth token --hostname talia-test.ghe.com --user second") echo token-of-second ;;
  "auth token --hostname talia-test.ghe.com") echo token-of-the-active-login ;;
  "config get -h talia-test.ghe.com user") echo active ;;
  *) exit 1 ;;
esac
"#;

/// The login that Settings choose for a checkout's repository is the agent's
/// `GH_TOKEN`, from the turn after the choice. An instance that brings a token
/// of its own keeps it.
#[tokio::test]
async fn the_agent_gets_the_github_login_chosen_for_its_checkout() {
    let home = Home::new();
    use_two_accounts(&home);
    let path = home.state_dir().join("settings.json");
    let text = std::fs::read_to_string(&path).expect("the settings");
    let mut settings = talia_json::parse(&text).expect("JSON");
    settings["sourceControlHosts"] = json!({"github": {"hosts": {HOST: {"account": "work"}}}});
    settings["providerInstances"]["claude_home"]["environment"]
        .as_array_mut()
        .expect("variables")
        .push(json!({"name": "GH_TOKEN", "value": "its-own-token", "sensitive": false}));
    std::fs::write(&path, talia_json::stringify(&settings)).expect("the settings");

    let remote = format!("https://{HOST}/acme/widgets.git");
    for args in [
        &["init", "--quiet"][..],
        &["remote", "add", "origin", &remote],
    ] {
        let done = std::process::Command::new("git")
            .args(args)
            .current_dir(home.project())
            .status();
        assert!(done.expect("git").success(), "git {args:?}");
    }
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).expect("a folder");
    let gh = bin.join("gh");
    std::fs::write(&gh, GH).expect("the fake gh");
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("a program");

    let mut start = command(&home);
    start.env(
        "PATH",
        format!("{}:{}", bin.display(), crate::server::path()),
    );
    let server = Server::start_as(&home, start).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project().await;
    for name in ["work", "home"] {
        let thread = format!("thread-{name}");
        path.create_on(&thread, &format!("claude_{name}")).await;
        let mut watch = Watch::open_thread(&home, &mut path.client, &thread).await;
        let run = path.say(&thread, name, None, "start_immediately").await;
        let end = watch.ended(&mut path.client, &run).await;
        assert_eq!(end, "completed", "{}", path.trouble());
    }
    for (name, token) in [("work", "token-of-work"), ("home", "its-own-token")] {
        let started = sessions(&home, name);
        assert_eq!(started.len(), 1, "{started:?}");
        assert_eq!(started[0]["ghToken"], token, "{name}");
    }

    let choice =
        json!({"sourceControlHosts": {"github": {"hosts": {HOST: {"account": "second"}}}}});
    let saved = path
        .client
        .call::<ServerUpdateSettingsRpc>(json!({ "patch": choice }))
        .await;
    assert!(saved.is_some(), "{}", path.client.report);
    let mut watch = Watch::open_thread(&home, &mut path.client, "thread-work").await;
    let run = path
        .say("thread-work", "again", None, "start_immediately")
        .await;
    let end = watch.ended(&mut path.client, &run).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let started = sessions(&home, "work");
    let tokens: Vec<&Value> = started.iter().map(|session| &session["ghToken"]).collect();
    assert_eq!(tokens, ["token-of-work", "token-of-second"]);

    let log = server.log.clone();
    let stored = Stored::read(&home).describe();
    drop(path);
    server.stop().await;
    assert!(!log.text().contains("token-of-"), "{}", log.text());
    assert!(!stored.contains("token-of-"), "{stored}");
    assert_eq!(processes_in(home.path()), Vec::<String>::new());
}
