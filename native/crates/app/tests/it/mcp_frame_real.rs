//! An app of an MCP server on the real server: the answer shows it, its document runs in the
//! server's browser, and what it calls reaches the server it came from. The agent and its MCP
//! server are scripted (`mcp_board.py`).

use std::os::unix::fs::PermissionsExt as _;
use std::time::Duration;

use rune::{Env, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server as Talia, server_program};

use crate::server::{now, until};
use crate::{FRAME, enter, settle};

/// Has `home` use the agent with the MCP server, which notes the calls of the app in `calls`.
fn board(home: &Home) -> std::path::PathBuf {
    let calls = home.path().join("calls");
    let fake = server_program().with_file_name("fake-claude");
    assert!(
        fake.exists(),
        "{} is missing: run native/scripts/server-programs",
        fake.display()
    );
    let script = include_str!("mcp_board.py")
        .replace("@FAKE@", &fake.display().to_string())
        .replace("@CALLS@", &calls.display().to_string());
    let path = home.path().join("board.py");
    std::fs::write(&path, script).expect("the script");
    let run = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(&path, run).expect("a program");
    let settings = serde_json::json!({"providerInstances": {"claudeAgent": {
        "driver": "claudeAgent", "enabled": true,
        "config": {"binaryPath": path},
    }}});
    let file = home.path().join("base/userdata/settings.json");
    std::fs::write(file, settings.to_string()).expect("the settings");
    calls
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut names = runtime.elements().into_iter();
    names.any(|one| {
        [one.accessible_name, one.text, one.label]
            .into_iter()
            .flatten()
            .any(|name| name == words)
    })
}

#[test]
fn a_real_server_shows_an_mcp_app_and_carries_its_calls() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let calls = board(&home);
    let (server, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let host = host_with(Store::in_home(&home.path().join("home")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    settle(&mut runtime);
    runtime.click("composer");
    enter(&mut runtime, "show the board");

    // The document ran, was refused one call, and asks for the other.
    until(&mut runtime, "the question of the app", |runtime| {
        says(runtime, "Allow board to run bump?")
    });
    assert!(!calls.exists(), "nothing is run before it is allowed");
    // The app's own document is drawn in the answer.
    assert!(runtime.find("held").is_some(), "no frame");
    // A new question takes no press at once.
    let asked = std::time::Instant::now();
    until(&mut runtime, "the question standing", |_| {
        asked.elapsed() > Duration::from_secs(1)
    });
    runtime.click("allow");
    until(&mut runtime, "the call at the MCP server", |_| {
        std::fs::read_to_string(&calls).is_ok_and(|calls| calls.ends_with('\n'))
    });
    settle(&mut runtime);
    let made = std::fs::read_to_string(&calls).expect("the calls");
    // The refused call never reached it, and the app was told why.
    assert_eq!(made.lines().count(), 1, "{made}");
    assert!(made.contains("mcp__board__bump"), "{made}");
    assert!(
        made.contains("The app's MCP server request failed."),
        "{made}"
    );
    drop(server);
}
