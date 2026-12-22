//! Two Claude accounts: instances of the same driver, each with a config folder
//! of its own.

use talia_contracts_rpc::ServerRefreshProvidersRpc;

use super::*;

const MODEL: &str = "claude-sonnet-4-6";

/// `work` and `home`, each with its folder and a variable that names it.
fn use_two_accounts(home: &Home) {
    std::fs::create_dir_all(home.state_dir()).expect("a folder");
    let account = |name: &str| {
        json!({
            "driver": "claudeAgent", "enabled": true, "displayName": format!("Claude ({name})"),
            "environment": [{"name": "ACCOUNT", "value": name, "sensitive": false}],
            "config": {
                "binaryPath": env!("CARGO_BIN_EXE_fake-claude"),
                "homePath": config_folder(home, name).display().to_string(),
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

fn config_folder(home: &Home, account: &str) -> PathBuf {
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
    async fn create_on(&mut self, thread: &str, instance: &str) {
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
    async fn say(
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
