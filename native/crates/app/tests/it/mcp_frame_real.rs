//! An app of an MCP server on the real server: the answer shows it, its document can be got from this
//! machine, and what it calls reaches the server it came from. The agent and its MCP server are
//! scripted (`mcp_board.py`), and so is the web engine: `native/web-linux/try` runs a real one.

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt as _;
use std::rc::Rc;
use std::time::Duration;

use rune::{Env, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::web_engine::mcp::Said;
use talia_native::web_engine::scripted::{Page, Scripted};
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

/// The app posts this to its host.
fn posts(page: &Page, data: Value) {
    page.says.borrow_mut().push(Said::App(data));
}

/// Waits for the answer to the app's request `id`.
fn answered(runtime: &mut Runtime<App>, page: &Page, id: u64) -> Value {
    let answer = std::cell::RefCell::new(Value::Null);
    until(runtime, "an answer to the app", |_| {
        let mut told = page.told().into_iter();
        if let Some(mut told) = told.find(|told| told["data"]["id"] == id) {
            answer.replace(told["data"].take());
        }
        !answer.borrow().is_null()
    });
    answer.take()
}

/// What is at an address of this machine, with its headers.
fn get(address: &str) -> String {
    let (at, path) = { address.strip_prefix("http://") }
        .and_then(|rest| rest.split_once('/'))
        .expect("an address");
    let mut stream = TcpStream::connect(at).expect("the door");
    write!(
        stream,
        "GET /{path} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n"
    )
    .expect("asked");
    let mut got = String::new();
    stream.read_to_string(&mut got).expect("answered");
    got
}

#[test]
fn a_real_server_shows_an_mcp_app_and_carries_its_calls() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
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
    let engine = Scripted::default();
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_web_engine(Some(Rc::new(engine.clone())), None);
    runtime.click("composer");
    enter(&mut runtime, "show the board");

    until(&mut runtime, "the app", |_| !engine.0.borrow().is_empty());
    let page = Rc::clone(&engine.0.borrow()[0]);
    let document = get(&page.address);
    assert!(document.starts_with("HTTP/1.1 200 "), "{document}");
    for part in [
        "content-security-policy: sandbox allow-scripts allow-forms\r\n",
        "t3-mcp-app-document",
        "The harbour board",
    ] {
        assert!(document.contains(part), "{part}: {document}");
    }
    let beside = page.address.replace("/app.html?", "/other.html?");
    assert!(get(&beside).starts_with("HTTP/1.1 404 "));

    // What the document does: it is refused one call, and asks for the other.
    page.says.borrow_mut().push(Said::Born);
    let call = |id: u64, method: &str, params: Value| {
        let data = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        posts(&page, data);
    };
    let hello = json!({ "protocolVersion": "2026-01-26", "appCapabilities": {},
        "appInfo": { "name": "board", "version": "1" } });
    call(1, "ui/initialize", hello);
    answered(&mut runtime, &page, 1);
    call(
        2,
        "tools/call",
        json!({ "name": "refresh_board", "arguments": {} }),
    );
    let refused = answered(&mut runtime, &page, 2)["error"]["message"].take();
    let bump = json!({ "name": "bump", "arguments": { "said": refused } });
    call(3, "tools/call", bump);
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
