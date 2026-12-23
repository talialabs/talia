//! The preview browser in the panel: what its controls send, and one page from the real server's
//! browser.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::atomic::{AtomicI64, Ordering};

use rune::{Env, Key, KeyEvent, PointerButton, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server, poll};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::browser::stream::{SET_UP_THE_HOST, Seen};
use talia_native_client::browser_settings::address_for;
use talia_native_client::{Action, Event, News, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::{FRAME, beside, enter, scene, scene_timed, settle};

const DUCK: &str = "https://duckduckgo.com/?q=%s";

fn actions(runtime: &Runtime<App>) -> &[Action] {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions
}

/// What was said to the page's socket.
fn told(runtime: &Runtime<App>) -> Vec<Value> {
    let message = |action: &Action| match action {
        Action::Tell { message, .. } => serde_json::from_str(message).ok(),
        _ => None,
    };
    actions(runtime).iter().filter_map(message).collect()
}

fn called(runtime: &Runtime<App>, method: &str) -> Option<Value> {
    actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
            _ => None,
        })
}

fn say(runtime: &mut Runtime<App>, seen: Seen) {
    let number = actions(runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Watch { number, .. } => Some(*number),
            _ => None,
        });
    let number = number.expect("a watched tab");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Seen { number, seen });
    });
    settle(runtime);
}

#[test]
fn what_is_typed_becomes_an_address_or_a_search() {
    for (typed, address) in [
        ("localhost:5173", "localhost:5173"),
        ("127.0.0.1:3000/a?b=1", "127.0.0.1:3000/a?b=1"),
        ("example.test/docs", "example.test/docs"),
        ("https://example.test", "https://example.test"),
        ("lamp oil", "https://duckduckgo.com/?q=lamp%20oil"),
        ("lighthouse", "https://duckduckgo.com/?q=lighthouse"),
    ] {
        assert_eq!(
            address_for(typed, DUCK).as_deref(),
            Some(address),
            "{typed}"
        );
    }
    assert_eq!(address_for("file:///etc/hosts", DUCK), None);
    assert_eq!(address_for("javascript:alert(1)", DUCK), None);
}

#[test]
fn the_address_row_and_the_pointer_speak_to_the_page() {
    let mut runtime = scene("browser");
    assert!(beside::tab(&runtime, "browser:tab-1").is_some());

    runtime.click("browser:Back");
    runtime.click("browser-address");
    enter(&mut runtime, "localhost:8080");
    settle(&mut runtime);
    let sent = told(&runtime);
    assert!(
        sent.contains(&json!({"type": "history", "delta": -1})),
        "{sent:?}"
    );
    let navigate = json!({"type": "navigate", "url": "localhost:8080"});
    assert!(sent.contains(&navigate), "{sent:?}");

    // The page has the keyboard after it.
    let focused = { runtime.elements().into_iter() }
        .find(|element| element.focused)
        .map(|element| element.path);
    let there = focused.as_deref();
    assert!(
        there.is_some_and(|path| path.ends_with("browser-page")),
        "{focused:?}"
    );
    runtime.key(KeyEvent::from(Key::Text("a".to_owned())));
    settle(&mut runtime);
    let keys: Vec<Value> = { told(&runtime).into_iter() }
        .filter(|message| message["type"] == "key" && message["key"] == "a")
        .collect();
    let text = keys.first().map(|key| &key["text"]);
    assert_eq!(text, Some(&json!("a")), "{:?}", told(&runtime));

    runtime.click("browser-page");
    let sent = told(&runtime);
    let pressed = |action: &str| {
        { sent.iter() }.any(|message| message["type"] == "mouse" && message["action"] == action)
    };
    assert!(pressed("down") && pressed("up"), "{sent:?}");

    // While the agent moves the page, nothing of this goes.
    say(
        &mut runtime,
        Seen::Said(json!({"type": "control", "controller": "agent", "canOperate": true})),
    );
    let before = told(&runtime).len();
    runtime.click("browser-page");
    runtime.key(KeyEvent::from(Key::Text("b".to_owned())));
    settle(&mut runtime);
    assert_eq!(told(&runtime).len(), before);
    runtime.click("browser-control");
    assert_eq!(told(&runtime).last(), Some(&json!({"type": "takeControl"})));
}

/// The page says again where it is while somebody writes another address.
#[test]
fn what_is_typed_in_the_address_stays_until_the_field_is_left() {
    let mut runtime = scene("browser");
    let address = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.page.address.text.to_string()
    };
    let page = address(&runtime);
    assert!(!page.is_empty());
    runtime.click("browser-address");
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Text("lamp".to_owned())));
    settle(&mut runtime);
    let hears = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| app.main_mut().expect("the main screen").sync_browser());
        settle(runtime);
    };
    hears(&mut runtime);
    assert_eq!(address(&runtime), "lamp");
    runtime.update(|_, tx| tx.blur());
    settle(&mut runtime);
    hears(&mut runtime);
    assert_eq!(address(&runtime), page);
}

#[test]
fn a_closed_tab_is_closed_on_the_server() {
    let mut runtime = scene("browser");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface("browser:tab-1");
    });
    settle(&mut runtime);
    let closed = called(&runtime, "preview.close").expect("a call");
    assert_eq!(closed["tabId"], "tab-1");
    assert!(beside::tab(&runtime, "browser:tab-1").is_none());
    let unwatched = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unwatch { .. }));
    assert!(unwatched);
}

#[test]
fn the_mouses_thumb_buttons_go_back_and_forward() {
    let mut runtime = scene("browser");
    let (x, y) = runtime.find("browser-page").expect("the page");
    for button in [PointerButton::Back, PointerButton::Forward] {
        runtime.button_down(x, y, button);
        runtime.button_up(x, y, button);
        settle(&mut runtime);
    }
    let sent = told(&runtime);
    let history: Vec<&Value> = { sent.iter() }
        .filter(|message| message["type"] == "history")
        .collect();
    let back = json!({"type": "history", "delta": -1});
    let forward = json!({"type": "history", "delta": 1});
    assert_eq!(history, [&back, &forward], "{sent:?}");
    // The page is not pressed by them.
    let pressed =
        { sent.iter() }.any(|message| message["type"] == "mouse" && message["action"] != "move");
    assert!(!pressed, "{sent:?}");
}

#[test]
fn a_pages_tab_is_duplicated_from_its_menu() {
    let mut runtime = scene("browser");
    let tab = beside::tab(&runtime, "browser:tab-1").expect("the tab");
    let (x, y) = runtime.find(&tab).expect("its place");
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    settle(&mut runtime);
    let item = { runtime.elements().into_iter() }
        .find(|element| element.accessible_name.as_deref() == Some("Duplicate"))
        .expect("the menu's line");
    let [x, y, w, h] = item.rect;
    runtime.pointer_down(x + w / 2.0, y + h / 2.0);
    runtime.pointer_up(x + w / 2.0, y + h / 2.0);
    settle(&mut runtime);
    let opened = called(&runtime, "preview.open").expect("a call");
    assert!(
        { opened["url"].as_str() }.is_some_and(|url| !url.is_empty()),
        "{opened}"
    );
}

#[test]
fn a_page_lost_to_a_restart_of_the_server_opens_again_in_its_place() {
    let mut runtime = scene("browser");
    let followed = { actions(&runtime).iter().rev() }.find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "subscribePreviewEvents" => {
            Some(*number)
        }
        _ => None,
    });
    let number = followed.expect("the followed tabs");
    let thread = runtime.state.main().expect("the main screen").thread_id();
    let thread = thread.expect("a thread").to_owned();
    // The first word of the server's next run.
    let event = json!({"type": "closed", "threadId": thread, "tabId": "tab_0",
        "serverEpoch": "two", "revision": 1});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let news = News::Values(vec![event]);
        main.heard(Event::Streamed { number, news });
    });
    settle(&mut runtime);
    let opened = called(&runtime, "preview.open").expect("a call");
    assert!(
        { opened["url"].as_str() }.is_some_and(|url| !url.is_empty()),
        "{opened}"
    );
    assert!(beside::tab(&runtime, "browser:tab-1").is_some());

    let number = { actions(&runtime).iter().rev() }.find_map(|action| match action {
        Action::Call { number, call, .. } if call.method == "preview.open" => Some(*number),
        _ => None,
    });
    let number = number.expect("its number");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let answer = Ok(json!({"tabId": "tab_2", "runtime": "server",
            "navStatus": {"_tag": "Loading", "url": "http://localhost:5173/", "title": ""}}));
        main.heard(Event::Answered { number, answer });
    });
    settle(&mut runtime);
    assert!(beside::tab(&runtime, "browser:tab_2").is_some());
    assert!(beside::tab(&runtime, "browser:tab-1").is_none());
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    let elements = runtime.elements();
    elements.iter().any(|element| {
        element
            .accessible_name
            .as_deref()
            .is_some_and(|name| name.contains(words))
            || element
                .text
                .as_deref()
                .is_some_and(|text| text.contains(words))
    })
}

#[test]
fn a_host_that_needs_setting_up_says_what_to_run() {
    let mut runtime = scene("browser");
    let reason = r#"{"need":"libraries","command":"sudo talia browser setup"}"#;
    let code = SET_UP_THE_HOST;
    say(
        &mut runtime,
        Seen::Over {
            code,
            reason: reason.to_owned(),
        },
    );
    assert!(shows(&runtime, "missing libraries"));
    assert!(shows(&runtime, "sudo talia browser setup"));
    assert!(
        beside::tab(&runtime, "browser-setup-copy").is_some() || named(&runtime, "Copy command")
    );
    let watched = |runtime: &Runtime<App>| {
        { actions(runtime).iter() }
            .filter(|action| matches!(action, Action::Watch { .. }))
            .count()
    };
    let before = watched(&runtime);
    runtime.click("browser-again");
    settle(&mut runtime);
    assert_eq!(watched(&runtime), before + 1);
}

#[test]
fn a_page_that_stays_without_a_picture_is_said_not_to_be_drawn() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let mut runtime = scene_timed("browser", || CLOCK.load(Ordering::SeqCst));
    runtime.update(|app, _| app.main_mut().expect("the main screen").reconnect_browser());
    say(&mut runtime, Seen::Open);
    let tick = |runtime: &mut Runtime<App>| {
        runtime.update(|app, tx| {
            poll(app, 0.0, tx);
        });
        settle(runtime);
    };
    CLOCK.fetch_add(9_000, Ordering::SeqCst);
    tick(&mut runtime);
    assert!(shows(&runtime, "Loading the page"));
    CLOCK.fetch_add(1_000, Ordering::SeqCst);
    tick(&mut runtime);
    assert!(shows(&runtime, "is not drawing it"));
    say(&mut runtime, Seen::Size(640, 400));
    tick(&mut runtime);
    assert!(!shows(&runtime, "is not drawing it"));
}

#[test]
fn a_found_server_is_opened_in_the_new_tab() {
    let mut runtime = scene("browser-empty");
    runtime.click("browser-server:localhost:5173");
    let navigate = json!({"type": "navigate", "url": "http://localhost:5173/"});
    assert!(told(&runtime).contains(&navigate), "{:?}", told(&runtime));
}

#[test]
fn an_empty_tab_offers_the_pages_gone_to_before_and_forgets_one() {
    let home = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("browser-empty");
    let store = Store::in_home(home.path());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.load_preferences(store.clone());
    });
    settle(&mut runtime);
    assert!(!shows(&runtime, "Recently used"));
    runtime.click("browser-server:localhost:5173");
    settle(&mut runtime);
    assert!(shows(&runtime, "Recently used"));
    assert!(
        named(&runtime, "Open localhost:5173"),
        "{:?}",
        told(&runtime)
    );
    let before = told(&runtime).len();
    runtime.click("browser-recent:localhost:5173");
    settle(&mut runtime);
    let navigate = json!({"type": "navigate", "url": "http://localhost:5173/"});
    assert_eq!(told(&runtime)[before..], [navigate]);
    runtime.click("browser-forget:localhost:5173");
    settle(&mut runtime);
    assert!(!shows(&runtime, "Recently used"));
}

fn named(runtime: &Runtime<App>, name: &str) -> bool {
    let elements = runtime.elements();
    { elements.iter() }.any(|element| element.accessible_name.as_deref() == Some(name))
}

/// Serves one page to whoever asks, for as long as the test runs.
pub(crate) fn small_page() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { continue };
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let _ = socket.read(&mut request);
                let page = "<!doctype html><title>Small page</title><body style=\"margin:0\">\
                            <button style=\"width:100vw;height:100vh;background:#e8702a\" \
                            onclick=\"document.title='Pressed'\">Press</button>";
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n{page}",
                    page.len()
                );
            });
        }
    });
    port
}

#[test]
fn a_local_page_is_opened_seen_and_pressed() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let port = small_page();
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
    until(&mut runtime, "a server with a browser", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.browser_supported())
    });

    settle(&mut runtime);
    beside::new_tab(&mut runtime);
    runtime.click("open:b");
    until(&mut runtime, "a new tab", |runtime| {
        runtime.find("browser-address").is_some()
    });
    runtime.click("browser-address");
    enter(&mut runtime, &format!("localhost:{port}"));
    until(&mut runtime, "the page's picture and title", |runtime| {
        let main = runtime.state.main();
        let seen = main.is_some_and(|main| {
            main.page
                .live
                .as_ref()
                .is_some_and(|live| live.size.is_some())
        });
        seen && named(runtime, "Small page")
    });

    runtime.click("browser-page");
    until(&mut runtime, "the press", |runtime| {
        named(runtime, "Pressed")
    });
    drop(runtime);
    tokio.block_on(server.kill());
}

/// The server's browser as Ubuntu leaves it: found, and stopped by the sandbox when it starts.
fn blocked_browser(home: &Home) {
    let source = include_str!("../../../../../crates/talia-preview/src/chrome/mod.rs");
    let version = source.split_once("pub const VERSION: &str = \"");
    let version = version.and_then(|(_, rest)| rest.split_once('"'));
    let (version, _) = version.expect("the version the server looks for");
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux64",
        ("linux", "aarch64") => "linux-arm64",
        _ => "mac-arm64",
    };
    let folder = home.path().join("base/tools/chrome-headless-shell");
    let folder = folder.join(platform).join(version);
    std::fs::create_dir_all(&folder).expect("a folder");
    let shell = folder.join("chrome-headless-shell");
    crate::issues::script(
        &shell,
        "#!/bin/sh\necho 'No usable sandbox!' >&2\nexit 133\n",
    );
}

#[test]
fn a_blocked_browser_is_explained_over_the_empty_panel() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    blocked_browser(&home);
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
    until(&mut runtime, "a server with a browser", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.browser_supported())
    });

    settle(&mut runtime);
    beside::new_tab(&mut runtime);
    runtime.click("open:b");
    until(&mut runtime, "what the host lacks", |runtime| {
        runtime.find("browser-setup-copy").is_some()
    });
    // An address typed meanwhile leaves it on screen.
    runtime.click("browser-address");
    enter(&mut runtime, "localhost:1");
    for _ in 0..20 {
        runtime.frame(FRAME);
    }
    assert!(runtime.find("browser-setup-copy").is_some());
    assert!(runtime.find("browser-again").is_some());
    drop(server);
}
