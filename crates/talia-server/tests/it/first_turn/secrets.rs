//! A variable that names a secret, all the way from 1Password's command line
//! (a stand-in for it) into the agent's own process.

use talia_contracts_rpc::ServerRefreshProvidersRpc;

use super::*;

const SECRET_VALUE: &str = "made-up-secret-quince";
const ROTATED: &str = "made-up-secret-medlar";

/// The `op` that `talia-secrets` records upstream with. No real one is run.
const STAND_IN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../talia-secrets/tests/upstream"
);

/// Claude, with its `ACCOUNT` variable naming a secret: the scripted `claude`
/// writes down what it finds in that variable when it starts a session.
fn use_claude_with_a_secret(home: &Home, config: &Path) {
    std::fs::create_dir_all(home.state_dir()).expect("a folder");
    let reference = json!({"provider": "vault", "reference": "op://walk/item/field"});
    let settings = json!({
        "secretProviders": {"vault": {
            "kind": "one_password", "label": "Vault",
            "config": {"account": "example.1password.com"},
        }},
        "providerInstances": {"claudeAgent": {
            "driver": "claudeAgent", "enabled": true,
            "environment": [
                {"name": "ACCOUNT", "value": "", "sensitive": true, "secret": reference},
            ],
            "config": {
                "binaryPath": env!("CARGO_BIN_EXE_fake-claude"),
                "homePath": config.display().to_string(),
            },
        }},
        "textGenerationModelSelection": {
            "instanceId": "claudeAgent", "model": "claude-haiku-4-5",
        },
    });
    let path = home.state_dir().join("settings.json");
    std::fs::write(path, talia_json::stringify(&settings)).expect("the settings");
}

/// A second Claude instance names a secret; the built in one names none.
fn use_a_second_claude_with_a_secret(home: &Home) {
    std::fs::create_dir_all(home.state_dir()).expect("a folder");
    let program = env!("CARGO_BIN_EXE_fake-claude");
    let reference = json!({"provider": "vault", "reference": "op://walk/item/field"});
    let settings = json!({
        "secretProviders": {"vault": {
            "kind": "one_password", "label": "Vault",
            "config": {"account": "example.1password.com"},
        }},
        "providerInstances": {
            "claudeAgent": {
                "driver": "claudeAgent", "enabled": true,
                "config": {"binaryPath": program},
            },
            "claude_work": {
                "driver": "claudeAgent", "enabled": true,
                "environment": [
                    {"name": "ACCOUNT", "value": "", "sensitive": true, "secret": reference},
                ],
                "config": {"binaryPath": program},
            },
        },
        "textGenerationModelSelection": {
            "instanceId": "claudeAgent", "model": "claude-haiku-4-5",
        },
    });
    let path = home.state_dir().join("settings.json");
    std::fs::write(path, talia_json::stringify(&settings)).expect("the settings");
}

#[tokio::test]
async fn a_vault_that_waits_holds_up_only_its_own_instance() {
    let home = Home::new();
    use_a_second_claude_with_a_secret(&home);
    let store = home.path().join("op-store");
    std::fs::create_dir_all(&store).expect("a folder");
    std::fs::write(store.join("hang"), "").expect("a vault that waits");

    let mut program = command(&home);
    program
        .env("PATH", format!("{STAND_IN}:{}", crate::server::path()))
        .env("FAKE_OP", &store);
    let server = Server::spawn(program).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let first = path.send("first", "hello").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    // The vault was asked, and still has not answered.
    assert!(store.join("calls").exists());

    drop(path);
    server.stop().await;
}

/// What each session the scripted `claude` started found in `ACCOUNT`.
fn accounts(config: &Path) -> Vec<String> {
    let started = std::fs::read_to_string(config.join("sessions.jsonl")).expect("a session");
    let account = |line| talia_json::parse(line).expect("JSON")["account"].clone();
    let found = started.lines().map(account);
    found
        .map(|found| found.as_str().unwrap_or_default().to_owned())
        .collect()
}

#[tokio::test]
async fn an_agent_reads_the_secret_its_variable_names() {
    let home = Home::new();
    let config = home.path().join("claude-config");
    use_claude_with_a_secret(&home, &config);
    let store = home.path().join("op-store");
    std::fs::create_dir_all(store.join("secrets")).expect("a folder");
    std::fs::write(store.join("secrets/op:__walk_item_field"), SECRET_VALUE).expect("a secret");

    let mut program = command(&home);
    program
        .env("PATH", format!("{STAND_IN}:{}", crate::server::path()))
        .env("FAKE_OP", &store);
    let server = Server::spawn(program).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let first = path.send("first", "hello").await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "completed", "{}", path.trouble());

    let before = accounts(&config);
    assert!(!before.is_empty());
    assert!(before.iter().all(|read| read == SECRET_VALUE), "{before:?}");

    // The secret is rotated and read again. The session that holds the old one
    // ends, so the next turn has the new one.
    std::fs::write(store.join("secrets/op:__walk_item_field"), ROTATED).expect("a secret");
    let reload = json!({"instanceId": "claudeAgent", "reloadSecrets": true});
    path.client
        .call::<ServerRefreshProvidersRpc>(reload)
        .await
        .expect("read again");
    let second = path.send("second", "and again").await;
    let end = watch.ended(&mut path.client, &second).await;
    assert_eq!(end, "completed", "{}", path.trouble());
    let after = accounts(&config);
    assert_eq!(after.last().map(String::as_str), Some(ROTATED), "{after:?}");

    let asked = std::fs::read_to_string(store.join("calls")).expect("`op` was run");
    for value in [SECRET_VALUE, ROTATED] {
        assert!(!asked.contains(value), "{asked}");
    }

    drop(path);
    let log = server.log.clone();
    server.stop().await;
    let log = log.text();
    assert!(!log.contains(SECRET_VALUE) && !log.contains(ROTATED));
    // The server wrote it nowhere: not into its settings, not into its database.
    for name in ["settings.json", "statev2.sqlite", "statev2.sqlite-wal"] {
        let bytes = std::fs::read(home.state_dir().join(name)).unwrap_or_default();
        for value in [SECRET_VALUE, ROTATED] {
            let found = bytes
                .windows(value.len())
                .any(|window| window == value.as_bytes());
            assert!(!found, "{name}");
        }
    }
}

/// Waits until the turn of `run` is in a command that only an interrupt ends.
async fn waiting(watch: &mut Watch<'_>, client: &mut Client, run: &str) {
    let what = format!("a command of {run}");
    watch
        .until(client, &what, |items| {
            items.iter().any(|item| {
                let payload = &item["event"]["payload"];
                payload["type"] == "command_execution"
                    && payload["status"] == "running"
                    && payload["runId"] == run
            })
        })
        .await;
}

/// A vault that locks in the middle of a turn changes nothing, nor does it
/// once it opens again with the same value. Another value ends the turn, as any
/// other change of a variable does.
#[tokio::test]
async fn a_vault_that_locks_ends_no_turn_and_a_rotated_secret_does() {
    let home = Home::new();
    let config = home.path().join("claude-config");
    use_claude_with_a_secret(&home, &config);
    let store = home.path().join("op-store");
    std::fs::create_dir_all(store.join("secrets")).expect("a folder");
    let secret = store.join("secrets/op:__walk_item_field");
    std::fs::write(&secret, SECRET_VALUE).expect("a secret");

    let mut program = command(&home);
    program
        .env("PATH", format!("{STAND_IN}:{}", crate::server::path()))
        .env("FAKE_OP", &store);
    let server = Server::spawn(program).await;
    let mut path = Steps {
        client: Client::connect(&server).await,
        home: &home,
        server: &server,
    };
    path.create_project_and_thread().await;
    let mut watch = Watch::open(&home, &mut path.client).await;
    let reload = json!({"instanceId": "claudeAgent", "reloadSecrets": true});

    let first = path.send("first", "wait").await;
    waiting(&mut watch, &mut path.client, &first).await;
    std::fs::write(store.join("locked"), "").expect("a lock");
    path.client
        .call::<ServerRefreshProvidersRpc>(reload.clone())
        .await
        .expect("checked while locked");
    // A save of the settings looks at every agent's process. The answer is read
    // as sent: the typed client has no type for a variable that names a secret
    // once the contract's schema has decoded it.
    let patch = json!({"patch": {"enableProviderUpdateChecks": false}});
    let id = path.client.request("server.updateSettings", patch).await;
    let saved = path.client.next(&id).await;
    assert_eq!(saved["exit"]["_tag"], "Success", "{}", path.trouble());
    std::fs::remove_file(store.join("locked")).expect("the lock");
    path.client
        .call::<ServerRefreshProvidersRpc>(reload.clone())
        .await
        .expect("read again");
    // Had either ended its agent, the run would have failed by now.
    path.dispatch(json!({
        "type": "run.interrupt", "commandId": "command-stop",
        "threadId": THREAD, "runId": first,
    }))
    .await;
    let end = watch.ended(&mut path.client, &first).await;
    assert_eq!(end, "interrupted", "{}", path.trouble());

    // What ends a turn is named in the log; the run itself shows the message
    // of its kind of failure.
    let why = "Provider instance claudeAgent was reconfigured.";
    let second = path.send("second", "wait again").await;
    waiting(&mut watch, &mut path.client, &second).await;
    let log = server.log.text();
    assert!(!log.contains(why), "{log}");
    std::fs::write(&secret, ROTATED).expect("a secret");
    path.client
        .call::<ServerRefreshProvidersRpc>(reload)
        .await
        .expect("read again");
    let end = watch.ended(&mut path.client, &second).await;
    assert_eq!(end, "failed", "{}", path.trouble());
    let mut log = server.log.clone();
    let said = log.wait(|line| line.contains(why).then_some(())).await;
    assert!(said.is_some(), "{}", path.trouble());

    drop(path);
    server.stop().await;
}
