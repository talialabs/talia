//! The preview browser in the panel: what its controls send, and one page from the real server's
//! browser.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server};
use talia_native::{SIZE, host_with};
use talia_native_client::browser::stream::Seen;
use talia_native_client::browser_settings::address_for;
use talia_native_client::{Action, Event, News, Refusal, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::{FRAME, beside, enter, scene, settle};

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

/// Finding 284's shape: a list of tabs that was refused was asked for again with every change of
/// the view. It waits for the next connection.
#[test]
fn a_list_of_tabs_that_was_refused_is_not_asked_for_with_every_change() {
    let mut runtime = scene("browser");
    let events = { actions(&runtime).iter() }
        .find_map(|action| match action {
            Action::Follow { number, follow } if follow.method == "subscribePreviewEvents" => {
                Some(*number)
            }
            _ => None,
        })
        .expect("the tabs are followed");
    let lists = |runtime: &Runtime<App>| -> Vec<u64> {
        { actions(runtime).iter() }
            .filter_map(|action| match action {
                Action::Call { number, call } if call.method == "preview.list" => Some(*number),
                _ => None,
            })
            .collect()
    };
    let changes = |runtime: &mut Runtime<App>| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let view = main.view.clone();
            main.show_at_once(view);
        });
        settle(runtime);
    };
    let again = |runtime: &mut Runtime<App>| {
        runtime.update(move |app, _| {
            app.main_mut()
                .expect("the main screen")
                .heard(Event::Streamed {
                    number: events,
                    news: News::Again,
                });
        });
        settle(runtime);
    };

    let before = lists(&runtime).len();
    again(&mut runtime);
    let asked = lists(&runtime);
    assert_eq!(asked.len(), before + 1, "a new connection asks");
    let number = asked[before];
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Err(Refusal {
                tag: "EnvironmentAuthorizationError".to_owned(),
                text: "No.".to_owned(),
            }),
        });
    });
    for _ in 0..3 {
        changes(&mut runtime);
    }
    assert_eq!(lists(&runtime).len(), before + 1);
    again(&mut runtime);
    assert_eq!(lists(&runtime).len(), before + 2);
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
fn a_found_server_is_opened_in_the_new_tab() {
    let mut runtime = scene("browser-empty");
    runtime.click("browser-server:localhost:5173");
    let navigate = json!({"type": "navigate", "url": "http://localhost:5173/"});
    assert!(told(&runtime).contains(&navigate), "{:?}", told(&runtime));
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
