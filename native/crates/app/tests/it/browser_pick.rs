//! Picking an element of a page: the button, what goes to the page's socket, and the chip.

use std::sync::atomic::{AtomicI64, Ordering};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server, poll};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::browser::stream::Seen;
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::{FRAME, beside, enter, scene, scene_timed, settle};

fn picks(runtime: &Runtime<App>) -> Vec<bool> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let pick = |action: &Action| {
        let Action::Tell { message, .. } = action else {
            return None;
        };
        let message: Value = serde_json::from_str(message).ok()?;
        (message["type"] == "pick").then(|| message["on"] == true)
    };
    actions.iter().filter_map(pick).collect()
}

fn say(runtime: &mut Runtime<App>, message: Value) {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let watched = actions.iter().rev().find_map(|action| match action {
        Action::Watch { number, .. } => Some(*number),
        _ => None,
    });
    let number = watched.expect("a watched tab");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Seen {
            number,
            seen: Seen::Said(message),
        });
    });
    settle(runtime);
}

/// What the conversation's message field holds.
fn words(runtime: &Runtime<App>) -> String {
    beside::talk(runtime, talia_native::app::Main::draft_words)
}

fn picking(runtime: &Runtime<App>) -> bool {
    runtime
        .state
        .main()
        .is_some_and(talia_native::app::Main::picking_element)
}

fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().into_iter().any(|element| {
        [element.text.as_deref(), element.label.as_deref()]
            .into_iter()
            .flatten()
            .any(|one| one.contains(words))
    })
}

/// The app's timers, run as a wake runs them.
fn tick(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

fn press_button(runtime: &mut Runtime<App>) {
    runtime.click("browser-pick");
    settle(runtime);
}

#[test]
fn a_picked_element_goes_into_the_message_and_escape_ends_picking() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    // The button is on only once the server has begun.
    press_button(&mut runtime);
    assert!(!picking(&runtime));
    say(&mut runtime, json!({"type": "picking"}));
    assert!(picking(&runtime));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!picking(&runtime));
    assert_eq!(picks(&runtime), [true, false]);

    press_button(&mut runtime);
    say(&mut runtime, json!({"type": "picking"}));
    let element = json!({"pageUrl": "http://localhost:5173/", "pageTitle": "Harbour",
        "tagName": "button", "selector": "#go", "htmlPreview": "<button id=\"go\">Go</button>",
        "styles": "display: block;", "rect": {"x": 10, "y": 10, "width": 80, "height": 30},
        "view": [500, 600]});
    say(&mut runtime, json!({"type": "picked", "element": element}));
    assert!(!picking(&runtime));
    let words = words(&runtime);
    assert!(
        words.starts_with("[Harbour](t3-context://v1/preview-annotation/"),
        "{words}"
    );
}

#[test]
fn picking_ends_once_the_page_is_no_longer_yours_to_control() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    press_button(&mut runtime);
    say(&mut runtime, json!({"type": "picking"}));
    assert!(picking(&runtime));
    say(
        &mut runtime,
        json!({"type": "control", "controller": "agent", "canOperate": true}),
    );
    assert!(!picking(&runtime));
    // What comes late of the picking that ended is not taken as a pick.
    let element = json!({"pageUrl": "http://localhost:5173/", "tagName": "button"});
    say(&mut runtime, json!({"type": "picked", "element": element}));
    assert!(!words(&runtime).contains("preview-annotation"));
}

#[test]
fn a_server_that_says_nothing_is_said_to_be_too_old_to_pick() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let mut runtime = scene_timed("browser", || CLOCK.load(Ordering::SeqCst));
    settle(&mut runtime);
    press_button(&mut runtime);
    CLOCK.fetch_add(4_000, Ordering::SeqCst);
    tick(&mut runtime);
    assert_eq!(picks(&runtime), [true]);
    CLOCK.fetch_add(2_000, Ordering::SeqCst);
    tick(&mut runtime);
    assert_eq!(picks(&runtime), [true, false]);
    assert!(!picking(&runtime));
    assert!(shows(&runtime, "cannot pick elements"));
}

#[test]
fn an_element_is_picked_on_a_real_servers_page() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let port = crate::browser::small_page();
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
    until(&mut runtime, "the page and its button", |runtime| {
        runtime.find("browser-pick").is_some()
    });

    // The page is one button: a press that picks it does not press it.
    runtime.click("browser-pick");
    runtime.click("browser-page");
    until(&mut runtime, "the chip", |runtime| {
        words(runtime).contains("preview-annotation")
    });
    assert!(words(&runtime).starts_with("[Small page]"));
    drop(runtime);
    tokio.block_on(server.kill());
}
