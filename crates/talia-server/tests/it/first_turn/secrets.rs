//! A variable that names a secret, all the way from 1Password's command line
//! (a stand-in for it) into the agent's own process.

use super::*;

const SECRET_VALUE: &str = "made-up-secret-quince";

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

    let started = std::fs::read_to_string(config.join("sessions.jsonl")).expect("a session");
    let accounts: Vec<Value> = started
        .lines()
        .map(|line| talia_json::parse(line).expect("JSON")["account"].clone())
        .collect();
    assert!(!accounts.is_empty());
    assert!(
        accounts.iter().all(|read| read == SECRET_VALUE),
        "{accounts:?}"
    );
    let asked = std::fs::read_to_string(store.join("calls")).expect("`op` was run");
    assert!(!asked.contains(SECRET_VALUE), "{asked}");

    drop(path);
    let log = server.log.clone();
    server.stop().await;
    assert!(!log.text().contains(SECRET_VALUE));
    // The server wrote it nowhere: not into its settings, not into its database.
    for name in ["settings.json", "statev2.sqlite", "statev2.sqlite-wal"] {
        let bytes = std::fs::read(home.state_dir().join(name)).unwrap_or_default();
        let found = bytes
            .windows(SECRET_VALUE.len())
            .any(|window| window == SECRET_VALUE.as_bytes());
        assert!(!found, "{name}");
    }
}
