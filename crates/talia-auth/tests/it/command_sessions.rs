//! The sessions of the program's own commands: what their tokens say.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use talia_app::ServerOptions;
use talia_auth::{CommandError, CommandSessions};
use talia_contracts::AuthEnvironmentScope as Scope;
use talia_kernel::Env;
use talia_prims::ManualClock;
use talia_store::{StateDir, Store};
use tempfile::TempDir;

use crate::support::{START, Script, write_private_files};

fn options(dir: &TempDir) -> ServerOptions {
    ServerOptions {
        host: None,
        port: 0,
        base_dir: dir.path().to_owned(),
        state_dir: dir.path().join("userdata"),
        cwd: dir.path().to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    }
}

async fn open(dir: &TempDir) -> Result<CommandSessions, CommandError> {
    let script = Arc::new(Script::default());
    *script.made_up.lock().unwrap() = Some(0);
    let env = Env {
        clock: Arc::new(ManualClock::at(START)),
        uuids: script.clone(),
    };
    CommandSessions::open(env, script, &options(dir)).await
}

fn claims(token: &str) -> Value {
    let payload = token.split('.').next().unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
}

#[tokio::test]
async fn a_command_gets_what_it_names_for_as_long_as_it_needs() {
    let dir = TempDir::new().unwrap();
    let state = dir.path().join("userdata");
    write_private_files(&state);
    let server = Store::open(talia_store::Options::new(StateDir::new(&state)))
        .await
        .unwrap();
    let sessions = open(&dir).await.unwrap();

    let agent = claims(&sessions.agent("a command").await.unwrap().token);
    assert_eq!(agent["sub"], "mcp-client");
    assert_eq!(agent["rtc"], "full-access");
    assert_eq!(agent.get("plk"), None);
    assert_eq!(
        agent["scopes"],
        json!([
            "orchestration:read",
            "orchestration:operate",
            "settings:write",
            "source-control:write"
        ])
    );
    let lasts = agent["exp"].as_i64().unwrap() - agent["iat"].as_i64().unwrap();
    assert_eq!(lasts, 30 * 24 * 60 * 60 * 1000);

    let client = sessions
        .client("a command", &[Scope::PreviewOperate])
        .await
        .unwrap();
    let said = claims(&client.token);
    assert_eq!(said["sub"], "cli");
    assert_eq!(said["scopes"], json!(["preview:operate"]));
    assert_eq!(said.get("rtc"), None);
    assert_eq!(said.get("plk"), None);
    let lasts = said["exp"].as_i64().unwrap() - said["iat"].as_i64().unwrap();
    assert_eq!(lasts, 2 * 60 * 1000);
    sessions.end(client.id).await.unwrap();
    server.close().await;
}

/// Under `sudo` a command must not leave files a server cannot read.
#[tokio::test]
async fn a_command_reads_the_key_and_writes_no_file_of_its_own() {
    let dir = TempDir::new().unwrap();
    let secrets = dir.path().join("userdata/secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    std::fs::write(secrets.join("server-signing-key.bin"), "").unwrap();
    let refused = open(&dir).await.err().unwrap();
    assert!(matches!(refused, CommandError::NoKey(_)), "{refused}");
    let key = std::fs::read(secrets.join("server-signing-key.bin")).unwrap();
    assert!(key.is_empty());

    std::fs::write(secrets.join("server-signing-key.bin"), "a key").unwrap();
    let state = dir.path().join("userdata");
    Store::open(talia_store::Options::new(StateDir::new(&state)))
        .await
        .unwrap()
        .close()
        .await;
    open(&dir).await.unwrap();
    assert!(!state.join("environment-id").exists());
}
