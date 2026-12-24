//! Picking elements of a page: the button, what goes to the page's socket, and the chip.

use std::cell::Cell;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::browser_mark::MarkTool;
use talia_native::app::{App, Main, Server, poll};
use talia_native::{SIZE, browser_scenes, dictation_scenes, host_with, scenes};
use talia_native_client::browser::stream::Seen;
use talia_native_client::dictation::{Ask, Heard};
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::server::{now, until};
use crate::{FRAME, beside, enter, scene, scene_timed, settle};

thread_local! {
    static TIME: Cell<i64> = const { Cell::new(scenes::NOW) };
}

/// The page of the browser, at a time the test moves.
pub(crate) fn marking_scene() -> Runtime<App> {
    scene_timed("browser", || TIME.get())
}

/// Presses a button of the panel once it takes presses.
pub(crate) fn press_panel(runtime: &mut Runtime<App>, key: &str) {
    TIME.set(TIME.get() + 500);
    press(runtime, key);
}

/// The same on a server's page, where the time is the real one.
pub(crate) fn once_live(runtime: &mut Runtime<App>) {
    let came = Instant::now();
    until(runtime, "the panel's buttons", |_| {
        came.elapsed() > Duration::from_millis(500)
    });
}

/// What went to the page's socket about picking, in order.
pub(crate) fn asked(runtime: &Runtime<App>) -> Vec<Value> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let pick = |action: &Action| {
        let Action::Tell { message, .. } = action else {
            return None;
        };
        let message: Value = serde_json::from_str(message).ok()?;
        (message["type"] == "pick").then_some(message)
    };
    actions.iter().filter_map(pick).collect()
}

pub(crate) fn say(runtime: &mut Runtime<App>, message: Value) {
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

pub(crate) fn shows(runtime: &Runtime<App>, words: &str) -> bool {
    runtime.elements().into_iter().any(|element| {
        [element.text.as_deref(), element.label.as_deref()]
            .into_iter()
            .flatten()
            .any(|one| one.contains(words))
    })
}

pub(crate) fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// The app's timers, run as a wake runs them: by every pane, of which only the one with the page
/// has its socket.
fn tick(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// The button is on only once the server has begun.
pub(crate) fn start(runtime: &mut Runtime<App>) {
    press(runtime, "browser-pick");
    assert!(!picking(runtime));
    say(runtime, json!({"type": "picking", "many": true}));
    assert!(picking(runtime));
}

pub(crate) fn selection(count: usize) -> Value {
    let elements: Vec<Value> = (0..count).map(|n| json!({"id": format!("e{n}")})).collect();
    json!({"type": "selection", "elements": elements, "view": [500, 600], "changes": 0})
}

fn element(id: &str, tag: &str, x: u32) -> Value {
    json!({"id": id, "rect": {"x": x, "y": 10, "width": 80, "height": 30},
        "element": {"pageUrl": "http://localhost:5173/", "pageTitle": "Harbour", "tagName": tag,
            "selector": format!("#{tag}"), "htmlPreview": format!("<{tag}></{tag}>"),
            "styles": "display: block;"}})
}

#[test]
fn several_elements_go_into_one_chip_with_what_is_said_of_them() {
    let mut runtime = marking_scene();
    settle(&mut runtime);
    start(&mut runtime);
    // Nothing is selected yet: nothing to add.
    assert!(runtime.find("browser-mark-add").is_none());
    say(&mut runtime, selection(2));
    assert!(shows(&runtime, "2 elements"));
    press(&mut runtime, "browser-mark-comment");
    enter_comment(&mut runtime, "Bigger");

    press_panel(&mut runtime, "browser-mark-add");
    let sent = asked(&runtime);
    assert_eq!(sent.last().map(|one| one["op"] == "submit"), Some(true));
    let attempt = sent.last().map(|one| one["try"].clone());
    // An answer to another try is not taken.
    say(
        &mut runtime,
        json!({"type": "picked", "try": 99, "elements": [], "view": [500, 600]}),
    );
    assert!(picking(&runtime));
    let answer = json!({"type": "picked", "try": attempt, "view": [500, 600],
        "elements": [element("e0", "button", 10), element("e1", "a", 120)],
        "styleChanges": []});
    say(&mut runtime, answer);
    assert!(!picking(&runtime));
    assert_eq!(
        asked(&runtime).last(),
        Some(&json!({"type": "pick", "on": false}))
    );
    let words = words(&runtime);
    assert!(
        words.starts_with("[Bigger](t3-context://v1/preview-annotation/"),
        "{words}"
    );
}

#[test]
fn added_where_the_page_lies_over_the_conversation_it_waits_in_its_field() {
    let mut runtime = marking_scene();
    let page = beside::tabs(&runtime).remove(0);
    beside::lay_over_conversation(&mut runtime, &page);
    assert_eq!(runtime.state.main().expect("main").panes().len(), 1);
    // In its new pane the page is watched again, and its picture comes anew.
    runtime.update(|app, _| browser_scenes::painted(app.main_mut().expect("main")));
    settle(&mut runtime);
    start(&mut runtime);
    say(&mut runtime, selection(1));
    press(&mut runtime, "browser-mark-comment");
    enter_comment(&mut runtime, "Bigger");
    press_panel(&mut runtime, "browser-mark-add");
    let attempt = asked(&runtime).last().map(|one| one["try"].clone());
    let answer = json!({"type": "picked", "try": attempt, "view": [500, 600],
        "elements": [element("e0", "button", 10)], "styleChanges": []});
    say(&mut runtime, answer);
    assert!(!picking(&runtime));
    beside::open_conversation(&mut runtime);
    let words = words(&runtime);
    assert!(words.starts_with("[Bigger](t3-context://"), "{words}");
    assert_eq!(runtime.state.main().expect("main").pictures().len(), 1);
}

/// Types into the comment, which has the keyboard.
fn enter_comment(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

/// Drags over the page from one point of its room to another, as parts of the room.
pub(crate) fn drag(runtime: &mut Runtime<App>, from: (f32, f32), to: (f32, f32)) {
    let mut elements = runtime.elements().into_iter();
    let page = elements.find(|one| one.path.ends_with("browser-page"));
    let [x, y, width, height] = page.expect("the page").rect;
    runtime.pointer_down(x + width * from.0, y + height * from.1);
    settle(runtime);
    runtime.pointer_move(x + width * to.0, y + height * to.1);
    settle(runtime);
    runtime.pointer_up(x + width * to.0, y + height * to.1);
    settle(runtime);
}

fn marked(runtime: &Runtime<App>) -> usize {
    runtime
        .state
        .main()
        .map_or(0, talia_native::app::Main::marked)
}

fn last(runtime: &Runtime<App>) -> Value {
    asked(runtime).pop().expect("something asked")
}

#[test]
fn boxes_and_lines_stand_with_the_elements_and_the_eraser_takes_them() {
    let mut runtime = marking_scene();
    settle(&mut runtime);
    start(&mut runtime);
    press(&mut runtime, "browser-mark-tool:Draw");
    drag(&mut runtime, (0.3, 0.3), (0.5, 0.4));
    assert_eq!(marked(&runtime), 1);
    assert!(runtime.find("browser-mark-strokes").is_some());

    // A box round nothing stays a box; one round elements selects them instead.
    press(&mut runtime, "browser-mark-tool:Region");
    // Below the line, clear of the panel, which stands beside what is marked.
    drag(&mut runtime, (0.4, 0.75), (0.6, 0.85));
    let rect = last(&runtime);
    assert_eq!(rect["op"], "rect");
    let boxed = |found: u32| json!({"type": "boxed", "found": found, "rect": rect.clone()});
    say(&mut runtime, boxed(2));
    assert_eq!(marked(&runtime), 1);
    say(&mut runtime, boxed(0));
    assert_eq!(marked(&runtime), 2);
    assert!(runtime.find("browser-mark-region:0").is_some());

    // The eraser asks the page first: an element there goes before a box.
    press(&mut runtime, "browser-mark-tool:Erase");
    drag(&mut runtime, (0.5, 0.8), (0.5, 0.8));
    let erase = last(&runtime);
    assert_eq!(erase["op"], "erase");
    let erased = |element: bool| json!({"type": "erased", "element": element, "x": erase["x"], "y": erase["y"]});
    say(&mut runtime, erased(true));
    assert_eq!(marked(&runtime), 2);
    say(&mut runtime, erased(false));
    assert_eq!(marked(&runtime), 1);
    assert!(runtime.find("browser-mark-region:0").is_none());

    say(&mut runtime, selection(1));
    press_panel(&mut runtime, "browser-mark-add");
    let attempt = last(&runtime)["try"].clone();
    say(
        &mut runtime,
        json!({"type": "picked", "try": attempt, "view": [500, 600],
            "elements": [element("e0", "button", 10)], "styleChanges": []}),
    );
    assert!(words(&runtime).contains("preview-annotation"));
    let main = runtime.state.main().expect("the main screen");
    assert_eq!(main.pictures().len(), 1);
}

#[test]
fn the_keys_take_the_tools_and_send_sends() {
    let mut runtime = marking_scene();
    settle(&mut runtime);
    start(&mut runtime);
    let tool = |runtime: &Runtime<App>| runtime.state.main().and_then(|main| main.mark_tool());
    press(&mut runtime, "browser-page");
    for (key, taken) in [
        ("r", MarkTool::Region),
        ("d", MarkTool::Draw),
        ("e", MarkTool::Erase),
        ("v", MarkTool::Select),
    ] {
        runtime.key(KeyEvent::from(Key::Text(key.to_owned())));
        settle(&mut runtime);
        assert_eq!(tool(&runtime), Some(taken), "{key}");
    }
    say(&mut runtime, selection(1));
    press_panel(&mut runtime, "browser-mark-send");
    let attempt = last(&runtime)["try"].clone();
    say(
        &mut runtime,
        json!({"type": "picked", "try": attempt, "view": [500, 600],
            "elements": [element("e0", "button", 10)], "styleChanges": []}),
    );
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let sent = actions.iter().rev().find_map(|action| match action {
        Action::Send { message, .. } => Some(message.clone()),
        _ => None,
    });
    let records = sent.expect("a message").context.expect("a context")["records"].clone();
    assert_eq!(records[0]["kind"], "preview-annotation");
    assert_eq!(records[0]["targetSummary"], "1 selected element");
    assert_eq!(records[0]["elementIds"], json!(["e0"]));
}

#[test]
fn escape_ends_picking_and_the_page_does_not_hear_it() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    start(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!picking(&runtime));
    assert_eq!(
        asked(&runtime),
        [
            json!({"type": "pick", "on": true}),
            json!({"type": "pick", "on": false})
        ]
    );
}

#[test]
fn picking_ends_once_the_page_is_no_longer_yours_to_control() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    start(&mut runtime);
    say(
        &mut runtime,
        json!({"type": "control", "controller": "agent", "canOperate": true}),
    );
    assert!(!picking(&runtime));
    // What comes late of the picking that ended is not taken.
    say(
        &mut runtime,
        json!({"type": "picked", "elements": [element("e0", "button", 10)], "view": [500, 600]}),
    );
    assert!(!words(&runtime).contains("preview-annotation"));
}

fn seen(runtime: &mut Runtime<App>, seen: Seen) {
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
        main.heard(Event::Seen { number, seen });
    });
    settle(runtime);
}

/// What each press and release sent so far says of picking.
fn presses(runtime: &Runtime<App>) -> Vec<bool> {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let press = |action: &Action| {
        let Action::Tell { message, .. } = action else {
            return None;
        };
        let message: Value = serde_json::from_str(message).ok()?;
        (message["type"] == "mouse" && message["action"] != "move")
            .then(|| message["picking"] == true)
    };
    actions.iter().filter_map(press).collect()
}

#[test]
fn presses_are_marked_while_picking_and_a_lost_socket_ends_it() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    start(&mut runtime);
    drag(&mut runtime, (0.3, 0.3), (0.3, 0.3));
    assert_eq!(presses(&runtime), [true, true]);
    seen(&mut runtime, Seen::Lost);
    assert!(!picking(&runtime));
    seen(&mut runtime, Seen::Open);
    say(
        &mut runtime,
        json!({"type": "control", "controller": "you", "canOperate": true}),
    );
    drag(&mut runtime, (0.3, 0.3), (0.3, 0.3));
    assert_eq!(presses(&runtime), [true, true, false, false]);
}

#[test]
fn a_picking_that_nobody_here_asked_for_is_ended() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    say(&mut runtime, json!({"type": "picking", "many": true}));
    assert!(!picking(&runtime));
    assert_eq!(asked(&runtime), [json!({"type": "pick", "on": false})]);
}

#[test]
fn a_server_that_picks_one_element_only_is_said_to_be_too_old() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    press(&mut runtime, "browser-pick");
    say(&mut runtime, json!({"type": "picking"}));
    assert_eq!(last(&runtime), json!({"type": "pick", "on": false}));
    assert!(shows(&runtime, "cannot pick elements"));
    // Boxes and lines can still be marked.
    assert!(picking(&runtime));
    assert!(runtime.find("browser-mark-tool:Select").is_none());
    assert!(runtime.find("browser-mark-tool:Draw").is_some());
}

#[test]
fn a_server_that_says_nothing_is_said_to_be_too_old_to_pick() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let mut runtime = scene_timed("browser", || CLOCK.load(Ordering::SeqCst));
    settle(&mut runtime);
    press(&mut runtime, "browser-pick");
    CLOCK.fetch_add(4_000, Ordering::SeqCst);
    tick(&mut runtime);
    assert_eq!(asked(&runtime).len(), 1);
    CLOCK.fetch_add(2_000, Ordering::SeqCst);
    tick(&mut runtime);
    assert_eq!(
        asked(&runtime).last(),
        Some(&json!({"type": "pick", "on": false}))
    );
    assert!(picking(&runtime));
    assert!(runtime.find("browser-mark-tool:Select").is_none());
    assert!(shows(&runtime, "cannot pick elements"));
}

#[test]
fn a_send_that_gets_no_answer_says_so_and_keeps_what_is_marked() {
    static CLOCK: AtomicI64 = AtomicI64::new(0);
    CLOCK.store(scenes::NOW, Ordering::SeqCst);
    let mut runtime = scene_timed("browser", || CLOCK.load(Ordering::SeqCst));
    settle(&mut runtime);
    start(&mut runtime);
    say(&mut runtime, selection(1));
    CLOCK.fetch_add(500, Ordering::SeqCst);
    press(&mut runtime, "browser-mark-add");
    CLOCK.fetch_add(6_000, Ordering::SeqCst);
    tick(&mut runtime);
    assert!(shows(&runtime, "No answer came from the page"));
    assert!(picking(&runtime));
    assert_eq!(marked(&runtime), 1);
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

    // The page is one button: a press that selects it does not press it.
    runtime.click("browser-pick");
    until(&mut runtime, "picking", picking);
    runtime.click("browser-page");
    until(&mut runtime, "the selected element", |runtime| {
        runtime.find("browser-mark-add").is_some()
    });
    once_live(&mut runtime);
    runtime.click("browser-mark-add");
    until(&mut runtime, "the panel to go", |runtime| {
        runtime.find("browser-mark-add").is_none()
    });
    // In one pane the page lies over the conversation, whose field has the chip and the picture.
    beside::open_conversation(&mut runtime);
    assert!(words(&runtime).starts_with("[Small page]"));
    assert_eq!(runtime.state.main().expect("main").pictures().len(), 1);
    drop(runtime);
    tokio.block_on(server.kill());
}

/// Its socket stays for the movie, so nothing but this ends the picking on it.
#[test]
fn a_recorded_page_that_is_left_is_put_back() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = scene("browser");
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    press(&mut runtime, "browser-record");
    start(&mut runtime);
    say(&mut runtime, selection(1));
    // The side pane goes, the page floats, and the player is closed.
    let mac = cfg!(target_os = "macos");
    let mods = rune::Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        alt: true,
        ..rune::Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('b'),
        mods,
    });
    settle(&mut runtime);
    press(&mut runtime, "float-close");
    assert_eq!(last(&runtime), json!({"type": "pick", "on": false}));
}

/// Until the server says it picks, a press on the page is nobody's: an older one would press it.
#[test]
fn nothing_is_pressed_while_the_server_was_asked_and_has_not_answered() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    press(&mut runtime, "browser-pick");
    drag(&mut runtime, (0.3, 0.3), (0.3, 0.3));
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let pressed = actions.iter().any(|action| {
        matches!(action, Action::Tell { message, .. }
            if message.contains("\"down\"") || message.contains("\"up\""))
    });
    assert!(!pressed);
}

/// The panel comes where the pointer may be: the second press of a double click sends nothing.
#[test]
fn a_press_as_the_panel_comes_does_nothing() {
    let mut runtime = marking_scene();
    settle(&mut runtime);
    start(&mut runtime);
    say(&mut runtime, selection(1));
    let before = asked(&runtime);
    press(&mut runtime, "browser-mark-send");
    press(&mut runtime, "browser-mark-cancel");
    assert!(picking(&runtime));
    assert_eq!(asked(&runtime), before);
    press_panel(&mut runtime, "browser-mark-add");
    assert_eq!(last(&runtime)["op"], "submit");
}

/// A page that is being marked on a device that can be dictated to, with a made-up microphone.
fn speaking() -> Runtime<App> {
    let mut runtime = marking_scene();
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::able(main, dictation_scenes::microphone());
    // The same server has its browser still.
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["serverBrowser"] = json!(true);
    main.set_config(&config);
    settle(&mut runtime);
    start(&mut runtime);
    say(&mut runtime, selection(1));
    runtime
}

fn told(runtime: &mut Runtime<App>, heard: Heard) {
    let main = runtime.state.main_mut().expect("the main screen");
    dictation_scenes::told(main, heard);
    settle(runtime);
}

fn comment(runtime: &Runtime<App>) -> String {
    let main = runtime.state.main().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    let comment = main.mark_comment(&thread, "tab-1").expect("a comment");
    comment.text.to_string()
}

#[test]
fn a_comment_is_spoken_and_a_send_waits_for_the_words() {
    let mut runtime = speaking();
    press(&mut runtime, "dictate:browser-mark-comment");
    let before = asked(&runtime);
    press_panel(&mut runtime, "browser-mark-send");
    // Not before the words are there.
    assert_eq!(asked(&runtime), before);
    told(&mut runtime, Heard::Transcript("Make it bluer.".to_owned()));
    assert_eq!(comment(&runtime), "Make it bluer.");
    assert_eq!(last(&runtime)["op"], "submit");
}

#[test]
fn escape_drops_the_words_first_and_a_lost_page_says_they_are_gone() {
    let mut runtime = speaking();
    press(&mut runtime, "dictate:browser-mark-comment");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    // Only what was being said is dropped.
    assert!(picking(&runtime));
    told(&mut runtime, Heard::Transcript("Too late.".to_owned()));
    assert_eq!(comment(&runtime), "");

    press(&mut runtime, "dictate:browser-mark-comment");
    say(
        &mut runtime,
        json!({"type": "control", "controller": "agent", "canOperate": true}),
    );
    assert!(!picking(&runtime));
    assert!(shows(&runtime, "What you were saying was not added."));
}

#[test]
fn the_dictation_keys_on_the_page_are_the_annotations() {
    let mut runtime = speaking();
    drag(&mut runtime, (0.8, 0.8), (0.8, 0.8));
    // `mod+shift+d`, the default of `composer.dictation`: once to record, once to write down.
    let mac = cfg!(target_os = "macos");
    for _ in 0..2 {
        runtime.key(KeyEvent {
            key: Key::Command('d'),
            mods: Mods {
                cmd: true,
                ctrl: !mac,
                logo: mac,
                shift: true,
                ..Mods::default()
            },
        });
        settle(&mut runtime);
    }
    told(&mut runtime, Heard::Transcript("From the page.".to_owned()));
    assert_eq!(comment(&runtime), "From the page.");
}

fn in_main(runtime: &mut Runtime<App>, run: impl FnOnce(&mut Main)) {
    runtime.update(|app, _| run(app.main_mut().expect("the main screen")));
    settle(runtime);
}

/// A marked page with a typed comment, and its thread.
fn noted() -> (Runtime<App>, String) {
    let mut runtime = marking_scene();
    start(&mut runtime);
    say(&mut runtime, selection(1));
    let main = runtime.state.main().expect("the main screen");
    let thread = main.thread_id().expect("a thread").to_owned();
    in_main(&mut runtime, |main| {
        let comment = main.mark_comment_mut(&thread, "tab-1").expect("a comment");
        comment.replace_text("Make it bluer.");
    });
    (runtime, thread)
}

#[test]
fn a_marked_page_that_is_left_ends_the_marking_and_keeps_the_comment() {
    let (mut runtime, thread) = noted();
    in_main(&mut runtime, |main| main.open_thread("t2"));
    // The page is put back, and nothing of the marking holds it.
    assert_eq!(last(&runtime), json!({"type": "pick", "on": false}));
    assert!(shows(
        &runtime,
        "What you marked is gone; your comment is kept."
    ));
    in_main(&mut runtime, |main| main.open_thread(&thread));
    assert!(!picking(&runtime));
    runtime.update(|app, _| browser_scenes::painted(app.main_mut().expect("main")));
    settle(&mut runtime);
    // The message about the loss lies over the page's buttons here: it is closed first.
    let close = runtime
        .elements()
        .into_iter()
        .find(|one| one.label.as_deref() == Some("Dismiss notification"))
        .expect("the message's button");
    press(&mut runtime, &close.path);
    // Its place takes the second press of a double one.
    TIME.set(TIME.get() + 250);
    runtime.update(|_, _| ());
    settle(&mut runtime);
    start(&mut runtime);
    say(&mut runtime, selection(1));
    assert_eq!(comment(&runtime), "Make it bluer.");
}

#[test]
fn leaving_a_marked_page_says_only_what_there_was() {
    // Nothing marked and nothing typed: nothing to say.
    let mut runtime = marking_scene();
    start(&mut runtime);
    in_main(&mut runtime, |main| main.open_thread("t2"));
    assert!(!shows(&runtime, "What you marked"));

    let mut runtime = marking_scene();
    start(&mut runtime);
    say(&mut runtime, selection(1));
    in_main(&mut runtime, |main| main.open_thread("t2"));
    assert!(shows(&runtime, "What you marked is gone."));
    assert!(!shows(&runtime, "your comment is kept"));

    // Only a comment of an earlier marking: nothing that was marked is gone.
    let (mut runtime, thread) = noted();
    say(&mut runtime, selection(0));
    in_main(&mut runtime, |main| main.open_thread("t2"));
    assert!(!shows(&runtime, "What you marked"));
    in_main(&mut runtime, |main| main.open_thread(&thread));
    assert_eq!(comment(&runtime), "Make it bluer.");
}

/// What went to the sockets of the shown server, in order.
fn done(main: &Main) -> &[Action] {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions
}

/// How many sockets of pages are open.
fn sockets(runtime: &Runtime<App>) -> usize {
    let done = done(runtime.state.main().expect("the main screen"));
    let opened = { done.iter() }.filter(|one| matches!(one, Action::Watch { .. }));
    let closed = { done.iter() }.filter(|one| matches!(one, Action::Unwatch { .. }));
    opened.count() - closed.count()
}

/// The conversation's pane takes the keyboard, and fills the window or no longer does.
fn fill_conversation(runtime: &mut Runtime<App>, filled: bool) {
    in_main(runtime, |main| {
        main.focus_pane(main.talk_pane());
        main.fill(filled);
    });
}

#[test]
fn a_page_behind_a_pane_that_fills_the_window_is_let_go_and_comes_back() {
    let (mut runtime, _) = noted();
    assert_eq!(sockets(&runtime), 1);
    fill_conversation(&mut runtime, true);
    assert_eq!(last(&runtime), json!({"type": "pick", "on": false}));
    assert_eq!(sockets(&runtime), 0);
    assert!(shows(
        &runtime,
        "What you marked is gone; your comment is kept."
    ));
    // Back without a press.
    fill_conversation(&mut runtime, false);
    assert_eq!(sockets(&runtime), 1);
    assert_eq!(comment(&runtime), "Make it bluer.");
}

#[test]
fn a_page_of_a_server_put_aside_is_let_go_and_said_on_the_one_shown() {
    let (mut runtime, _) = noted();
    runtime.update(|app, tx| app.look_away_and_back(tx));
    settle(&mut runtime);
    assert!(
        asked(&runtime)
            .iter()
            .any(|one| *one == json!({"type": "pick", "on": false}))
    );
    assert!(!picking(&runtime));
    assert!(shows(
        &runtime,
        "What you marked is gone; your comment is kept."
    ));
    // Shown again, so is the page.
    assert_eq!(sockets(&runtime), 1);

    // While it is aside, nothing of it is watched.
    let mut runtime = marking_scene();
    start(&mut runtime);
    runtime.state.put_aside_scripted("env");
    let aside = runtime.state.scripted_aside("env").expect("the screen");
    let closed = { done(aside).iter() }.any(|one| matches!(one, Action::Unwatch { .. }));
    assert!(closed);
}

#[test]
fn a_marked_page_behind_another_tab_is_let_go() {
    let (mut runtime, _) = noted();
    beside::lay_over_conversation(&mut runtime, "browser:tab-1");
    beside::open_conversation(&mut runtime);
    assert_eq!(sockets(&runtime), 0);
    assert_eq!(last(&runtime), json!({"type": "pick", "on": false}));
}

#[test]
fn what_is_being_said_about_a_page_that_is_hidden_is_named_as_lost() {
    let mut runtime = speaking();
    press(&mut runtime, "dictate:browser-mark-comment");
    fill_conversation(&mut runtime, true);
    assert!(shows(&runtime, "What you were saying was not added."));
    told(&mut runtime, Heard::Transcript("Too late.".to_owned()));
    assert_eq!(comment(&runtime), "");
}

#[test]
fn what_is_being_said_when_a_server_is_put_aside_is_still_written_down() {
    let mut runtime = speaking();
    press(&mut runtime, "dictate:browser-mark-comment");
    runtime.update(|app, tx| app.look_away_and_back(tx));
    settle(&mut runtime);
    assert!(shows(&runtime, "What you marked is gone."));
    assert!(!shows(&runtime, "What you were saying was not added."));
    told(&mut runtime, Heard::Transcript("Make it bluer.".to_owned()));
    // The mark is gone with the page's socket, so the words come in a message.
    assert!(shows(&runtime, "Make it bluer."));
    let main = runtime.state.main().expect("the main screen");
    let asks = dictation_scenes::asked(main);
    let count = |what: fn(&Ask) -> bool| asks.iter().filter(|ask| what(ask)).count();
    assert_eq!(count(|ask| matches!(ask, Ask::Finish { .. })), 1);
    assert_eq!(count(|ask| matches!(ask, Ask::Cancel { .. })), 0);
}

/// A movie keeps the socket of its page, and our server ends nobody's control by itself.
#[test]
fn a_recorded_page_that_is_left_gives_up_control_and_is_recorded_on() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = marking_scene();
    runtime.state.downloads = Some(folder.path().to_owned());
    runtime.update(|_, _| ());
    settle(&mut runtime);
    press(&mut runtime, "browser-record");
    fill_conversation(&mut runtime, true);
    let main = runtime.state.main().expect("the main screen");
    let released = { done(main).iter() }.any(
        |one| matches!(one, Action::Tell { message, .. } if message.contains("releaseControl")),
    );
    assert!(released);
    assert_eq!(sockets(&runtime), 1);
}

/// Too narrow for two panes, the one with the keyboard is all there is.
#[test]
fn a_page_a_narrow_window_does_not_draw_is_not_watched() {
    let mut runtime = crate::scene_in("browser", (700.0, 640.0), || scenes::NOW);
    // Whichever pane had the keyboard at first: now the conversation has it.
    in_main(&mut runtime, |main| main.focus_pane(main.talk_pane()));
    assert_eq!(sockets(&runtime), 0);
}

/// The page asks for a word, with one of its own already in the field.
fn prompts(runtime: &mut Runtime<App>, message: &str, id: &str) {
    let dialog = json!({"type": "prompt", "message": message, "defaultValue": "Brass",
        "dialogId": id});
    let control = json!({"type": "control", "controller": "you", "canOperate": true,
        "dialog": dialog});
    say(runtime, control);
}

fn types(runtime: &mut Runtime<App>, key: &str, words: &str) {
    runtime.click(key);
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

#[test]
fn a_half_typed_answer_comes_back_to_its_own_question_alone() {
    let mut runtime = crate::scene("browser");
    let away_and_back = |runtime: &mut Runtime<App>| {
        fill_conversation(runtime, true);
        assert_eq!(sockets(runtime), 0);
        fill_conversation(runtime, false);
        assert_eq!(sockets(runtime), 1);
    };
    prompts(&mut runtime, "Name the lamp", "one");
    types(&mut runtime, "browser-dialog-answer", "xq");
    // Twice: what came back waits again.
    for _ in 0..2 {
        away_and_back(&mut runtime);
        prompts(&mut runtime, "Name the lamp", "one");
        assert!(shows(&runtime, "xq"));
    }
    // Another question has its own words, and the first one's are gone with it.
    away_and_back(&mut runtime);
    prompts(&mut runtime, "Name the ship", "two");
    assert!(shows(&runtime, "Brass") && !shows(&runtime, "xq"));
    away_and_back(&mut runtime);
    prompts(&mut runtime, "Name the lamp", "one");
    assert!(!shows(&runtime, "xq"));
    // The same words asked a second time are a second question.
    types(&mut runtime, "browser-dialog-answer", "xq");
    away_and_back(&mut runtime);
    prompts(&mut runtime, "Name the lamp", "three");
    assert!(shows(&runtime, "Brass") && !shows(&runtime, "xq"));
}

#[test]
fn a_narrow_window_keeps_an_answer_and_a_name_and_no_password() {
    let mut runtime = crate::scene_in("browser", (700.0, 640.0), || scenes::NOW);
    let front = |runtime: &mut Runtime<App>, page: bool| {
        in_main(runtime, |main| {
            let talk = main.talk_pane();
            let other = main.panes().into_iter().find(|one| *one != talk);
            main.focus_pane(if page {
                other.expect("the page's")
            } else {
                talk
            });
        });
    };
    let away_and_back = |runtime: &mut Runtime<App>| {
        front(runtime, false);
        assert_eq!(sockets(runtime), 0);
        front(runtime, true);
        assert_eq!(sockets(runtime), 1);
    };
    front(&mut runtime, true);
    prompts(&mut runtime, "Name the lamp", "one");
    types(&mut runtime, "browser-dialog-answer", "xq");
    away_and_back(&mut runtime);
    prompts(&mut runtime, "Name the lamp", "one");
    assert!(shows(&runtime, "xq"));

    let sign_in = json!({"type": "control", "controller": "you", "canOperate": true,
        "dialog": {"type": "auth", "message": "Sign in", "defaultValue": "",
            "authChallengeId": "who", "dialogId": "two"}});
    say(&mut runtime, sign_in.clone());
    types(&mut runtime, "browser-username:who", "ann");
    types(&mut runtime, "browser-password:who", "tide");
    away_and_back(&mut runtime);
    say(&mut runtime, sign_in);
    let main = runtime.state.main().expect("the main screen");
    let asked = main.browser_sign_in().expect("the sign-in");
    assert_eq!(asked.username.text.to_string(), "ann");
    assert_eq!(asked.password.text.to_string(), "");
}

/// The answer can come when another thread is shown already and the page not yet let go.
#[test]
fn a_picture_on_its_way_does_not_go_to_the_thread_that_is_shown() {
    let (mut runtime, thread) = noted();
    press_panel(&mut runtime, "browser-mark-add");
    let attempt = asked(&runtime).last().map(|one| one["try"].clone());
    let answer = json!({"type": "picked", "try": attempt, "view": [500, 600],
        "elements": [element("e0", "button", 10)], "styleChanges": []});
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
        main.open_thread("t2");
        main.heard(Event::Seen {
            number,
            seen: Seen::Said(answer),
        });
    });
    settle(&mut runtime);
    for of in ["t2", &thread] {
        in_main(&mut runtime, |main| main.open_thread(of));
        assert_eq!(words(&runtime), "", "{of}");
        let main = runtime.state.main().expect("the main screen");
        assert_eq!(main.pictures().len(), 0, "{of}");
    }
}
