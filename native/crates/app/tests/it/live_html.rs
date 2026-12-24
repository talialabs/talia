//! A shown page that runs: when it is run and closed, what goes to it and what it may ask for.

use rune::{Env, Key, KeyEvent, Runtime};
use talia_native::app::html::{Place, Size, Spot};
use talia_native::app::{App, Server};
use talia_native::scenes;
use talia_native::{SIZE, host_with, html_scenes};
use talia_native_client::attached::{Decoded, File, Source};
use talia_native_client::browser::stream::Seen;
use talia_native_client::browser::{Act, Button};
use talia_native_client::{Action, Event, Store, html};
use talia_native_testing::{Home, Server as Real};

use crate::server::{now, until};
use crate::{FRAME, enter, scene, settle};

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut names = runtime.elements().into_iter();
    names.any(|one| {
        [one.accessible_name, one.text, one.label]
            .into_iter()
            .flatten()
            .any(|name| name == words)
    })
}

/// What was asked of the server since this was last read.
fn actions(runtime: &mut Runtime<App>) -> Vec<Action> {
    let main = runtime.state.main_mut().expect("the main screen");
    let Server::Scripted(actions) = &mut main.server else {
        panic!("a scene has no server");
    };
    std::mem::take(actions)
}

/// The still picture of a page that is `whole` tall, with the mark of one that moves or not.
fn picture(whole: u32, moves: bool) -> File {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(37, 0);
    bytes.extend_from_slice(b"taHt");
    bytes.extend_from_slice(&whole.to_be_bytes());
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(if moves { b"taMv" } else { b"IDAT" });
    File {
        bytes: bytes.into(),
        decoded: Some(Decoded {
            natural: (72, whole / 10),
            size: (72, whole / 10),
            rgba: vec![90; 72 * (whole / 10) as usize * 4],
        }),
    }
}

/// Answers the still pictures that are asked for, and gives what else was asked.
fn draw(runtime: &mut Runtime<App>, whole: u32, moves: bool) -> Vec<Action> {
    let mut rest = Vec::new();
    loop {
        let waiting = actions(runtime);
        if waiting.is_empty() {
            return rest;
        }
        for action in waiting {
            match action {
                Action::Fetch {
                    number,
                    source: Source::Own(path),
                    ..
                } if path.starts_with("/api/talia/") => {
                    let main = runtime.state.main_mut().expect("the main screen");
                    main.heard(Event::Fetched {
                        number,
                        file: Ok(picture(whole, moves)),
                    });
                    settle(runtime);
                }
                other => rest.push(other),
            }
        }
    }
}

fn spot(runtime: &Runtime<App>) -> Spot {
    Spot {
        pane: runtime.state.main().expect("the main screen").pane(),
        place: Place::Conversation,
    }
}

fn watched(actions: &[Action]) -> Vec<(u64, String)> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Watch { number, watch } => Some((*number, watch.path.clone())),
            _ => None,
        })
        .collect()
}

fn unwatched(actions: &[Action]) -> Vec<u64> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Unwatch { number } => Some(*number),
            _ => None,
        })
        .collect()
}

fn told(actions: &[Action]) -> Vec<String> {
    actions
        .iter()
        .filter_map(|action| match action {
            Action::Tell { message, .. } => Some(message.0.clone()),
            _ => None,
        })
        .collect()
}

fn seen(runtime: &mut Runtime<App>, number: u64, seen: Seen) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Seen { number, seen });
    settle(runtime);
}

fn said(runtime: &mut Runtime<App>, number: u64, message: serde_json::Value) {
    seen(runtime, number, Seen::Said(message));
}

/// Points at the still picture and lets the first picture of the running page come.
fn run(runtime: &mut Runtime<App>) -> u64 {
    runtime.click("run-page");
    settle(runtime);
    let asked = actions(runtime);
    let watched = watched(&asked);
    assert_eq!(watched.len(), 1, "{asked:?}");
    let number = watched[0].0;
    seen(runtime, number, Seen::Open);
    seen(runtime, number, Seen::Size(72, 26));
    number
}

#[test]
fn a_still_page_is_run_when_it_is_used_and_closed_when_it_is_not_seen() {
    let mut runtime = scene("html-page");
    let rest = draw(&mut runtime, 260, false);
    assert_eq!(
        watched(&rest),
        [],
        "a page that stands still is not run by itself"
    );
    runtime.click("run-page");
    settle(&mut runtime);
    let asked = watched(&actions(&mut runtime));
    assert_eq!(asked.len(), 1);
    let (number, path) = &asked[0];
    assert!(
        path.starts_with("/api/talia/page-live?thread=scene&page=scene-0f8fad5b"),
        "{path}"
    );
    assert!(path.contains("&height=260&"), "{path}");
    let running = "Lamp hours, running";
    assert!(
        !says(&runtime, running),
        "the still one stays until a picture comes"
    );
    seen(&mut runtime, *number, Seen::Open);
    seen(&mut runtime, *number, Seen::Size(72, 26));
    assert!(says(&runtime, running));

    html_scenes::without_page(&mut runtime.state);
    settle(&mut runtime);
    assert_eq!(unwatched(&actions(&mut runtime)), [*number]);
}

#[test]
fn a_page_that_moves_runs_by_itself() {
    let mut runtime = scene("html-page");
    let rest = draw(&mut runtime, 260, true);
    assert_eq!(watched(&rest).len(), 1, "{rest:?}");
}

#[test]
fn a_page_taller_than_the_server_runs_stays_a_picture() {
    let mut runtime = scene("html-page");
    draw(&mut runtime, 4001, true);
    let spot = spot(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.run_page(spot, html_scenes::ATTACHMENT, true);
    assert_eq!(watched(&actions(&mut runtime)), []);
}

#[test]
fn a_link_is_opened_only_after_a_press_and_only_to_the_web() {
    let mut runtime = scene("html-page");
    draw(&mut runtime, 260, false);
    let number = run(&mut runtime);
    let link = |url: &str| serde_json::json!({"type": "link", "url": url, "held": true});
    let opened = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.open_page_links()
    };
    let press = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.page_mouse(
            number,
            Act::Down,
            (10.0, 10.0),
            Button::Left,
            1,
            0,
            scenes::NOW,
        );
        main.page_mouse(
            number,
            Act::Up,
            (10.0, 10.0),
            Button::Left,
            1,
            0,
            scenes::NOW,
        );
    };
    // Nobody pressed: a page cannot open anything by itself.
    said(&mut runtime, number, link("https://example.org/a"));
    assert!(opened(&mut runtime).is_empty());
    press(&mut runtime);
    said(&mut runtime, number, link("javascript:alert(1)"));
    said(&mut runtime, number, link("file:///etc/passwd"));
    said(&mut runtime, number, link("https://example.org/a"));
    said(&mut runtime, number, link("https://example.org/b"));
    assert_eq!(
        opened(&mut runtime),
        ["https://example.org/a"],
        "one for a press"
    );
    let sent = told(&actions(&mut runtime));
    assert!(sent.iter().any(|one| one.contains("\"down\"")), "{sent:?}");
    // A press is good for a moment only, and not after the page lost the keyboard.
    press(&mut runtime);
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .page_time(scenes::NOW + 6_000);
    said(&mut runtime, number, link("https://example.org/later"));
    assert!(opened(&mut runtime).is_empty());
    press(&mut runtime);
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .leave_page(number);
    said(&mut runtime, number, link("https://example.org/left"));
    assert!(opened(&mut runtime).is_empty());
}

/// A running page that shows the list of a `<select>`, with the keyboard in the page.
fn listing() -> (Runtime<App>, u64) {
    let mut runtime = scene("html-page");
    draw(&mut runtime, 260, false);
    let number = run(&mut runtime);
    runtime.click(&format!("live-page-{number}"));
    settle(&mut runtime);
    let label = |label: &str| serde_json::json!({"label": label, "disabled": false});
    let menu = serde_json::json!({"type": "selectMenu", "id": "tide", "selectedIndex": 0,
        "options": [label("Ebb"), label("Flood")], "x": 10, "y": 10, "width": 60, "height": 20});
    said(&mut runtime, number, menu);
    assert!(runtime.find("choices").is_some());
    actions(&mut runtime);
    (runtime, number)
}

#[test]
fn the_list_of_a_page_closes_with_tab_escape_and_the_keyboard_elsewhere() {
    for key in [Key::Tab, Key::Escape] {
        let (mut runtime, number) = listing();
        runtime.key(KeyEvent::from(key.clone()));
        runtime.key_up(KeyEvent::from(key.clone()));
        settle(&mut runtime);
        assert!(runtime.find("choices").is_none(), "{key:?}");
        // The page hears nothing of it, and has the keyboard still: the next one is its own.
        assert!(told(&actions(&mut runtime)).is_empty(), "{key:?}");
        runtime.key(KeyEvent::from(key.clone()));
        settle(&mut runtime);
        assert_eq!(told(&actions(&mut runtime)).len(), 1, "{key:?}, {number}");
    }
    let (mut runtime, _) = listing();
    runtime.click("message");
    settle(&mut runtime);
    assert!(runtime.find("choices").is_none());
    // A press in the list is no way out of it.
    let (mut runtime, _) = listing();
    runtime.click("choice-1");
    settle(&mut runtime);
    let told = told(&actions(&mut runtime));
    let chosen = told.iter().find(|one| one.contains("selectMenu"));
    assert!(
        chosen.is_some_and(|one| one.contains("\"index\":1")),
        "{told:?}"
    );
}

#[test]
fn a_page_that_is_refused_says_why_and_is_not_tried_round_and_round() {
    let mut runtime = scene("html-page");
    draw(&mut runtime, 260, true);
    let spot = spot(&runtime);
    let number = {
        let main = runtime.state.main().expect("the main screen");
        main.html.live.all()[0].number
    };
    actions(&mut runtime);
    let why = "This server is busy with other pages somebody looks at.";
    seen(
        &mut runtime,
        number,
        Seen::Over {
            code: 4500,
            reason: why.to_owned(),
        },
    );
    assert!(says(&runtime, why));
    assert_eq!(watched(&actions(&mut runtime)), []);
    // The pointer left and came back: it is tried once more.
    let main = runtime.state.main_mut().expect("the main screen");
    main.left_page(spot, html_scenes::ATTACHMENT);
    main.run_page(spot, html_scenes::ATTACHMENT, true);
    settle(&mut runtime);
    assert_eq!(watched(&actions(&mut runtime)).len(), 1);
}

#[test]
fn a_broken_connection_gives_the_still_picture_back() {
    let mut runtime = scene("html-page");
    draw(&mut runtime, 260, false);
    let number = run(&mut runtime);
    seen(&mut runtime, number, Seen::Lost);
    assert!(!says(&runtime, "Lamp hours, running"));
    assert_eq!(unwatched(&actions(&mut runtime)), [number]);
}

/// One page longer than a strip, drawn and run by the real server: its pictures come, and the
/// pointer reaches it.
#[test]
fn the_real_server_draws_a_long_page_in_strips_and_runs_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    if !home.browser() {
        return;
    }
    let (server, link) = tokio.block_on(async {
        let server = Real::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let folder = home.path().join("base/userdata/attachments");
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(
        folder.join(format!("{}.html", html_scenes::ATTACHMENT)),
        "<!doctype html><style>html,body{margin:0}</style>\
         <a href='https://example.org/' style='display:block;height:2500px'>all of it</a>",
    )
    .expect("a page");

    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });

    let output = serde_json::json!({"htmlRender": {"attachmentId": html_scenes::ATTACHMENT,
        "title": "Lamp hours", "height": 2000}});
    let page = html::of("html_render", &output, "completed", "scene").expect("a page");
    let spot = spot(&runtime);
    let size = Size {
        width: 400,
        scale: 1,
        dark: false,
        background: 0,
    };
    let main = runtime.state.main_mut().expect("the main screen");
    main.page_sized(spot, &page, size);
    main.page_seen(spot, &page, 0, true);
    main.page_seen(spot, &page, 1, true);
    until(&mut runtime, "both strips", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let stack = main.html.stack(spot, html_scenes::ATTACHMENT);
        stack.is_some_and(|stack| {
            stack.strips.len() == 2 && stack.strips.iter().all(|one| one.drawn.is_some())
        })
    });

    let main = runtime.state.main_mut().expect("the main screen");
    main.run_page(spot, html_scenes::ATTACHMENT, true);
    until(&mut runtime, "a picture of the running page", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.html.live.all().iter().any(|one| one.ready)
    });
    let main = runtime.state.main_mut().expect("the main screen");
    let number = main.html.live.all()[0].number;
    main.page_mouse(number, Act::Move, (100.0, 100.0), Button::None, 0, 0, now());
    until(&mut runtime, "the pointer's answer", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        main.html
            .live
            .all()
            .iter()
            .any(|one| one.cursor == "pointer")
    });
    tokio.block_on(server.kill());
}

/// The widths of the pictures asked for in `actions`, answered so that nothing waits.
fn widths(runtime: &mut Runtime<App>) -> Vec<u32> {
    let mut widths = Vec::new();
    loop {
        let waiting = actions(runtime);
        if waiting.is_empty() {
            return widths;
        }
        for action in waiting {
            let Action::Fetch {
                number,
                source: Source::Own(path),
                ..
            } = action
            else {
                continue;
            };
            let Some((_, after)) = path.split_once("&width=") else {
                continue;
            };
            let width = after.split('&').next().and_then(|width| width.parse().ok());
            widths.push(width.expect("a width"));
            let main = runtime.state.main_mut().expect("the main screen");
            let file = Ok(picture(260, false));
            main.heard(Event::Fetched { number, file });
            settle(runtime);
        }
    }
}

#[test]
fn the_large_view_lays_the_page_out_again_at_every_zoom_up_to_its_limits() {
    let mut runtime = scene("html-page");
    widths(&mut runtime);
    runtime.click("enlarge");
    settle(&mut runtime);
    let whole = widths(&mut runtime);
    let whole = *whole.first().expect("the large picture");
    assert!(says(&runtime, "100%"));
    runtime.click("zoom-in");
    settle(&mut runtime);
    let asked = widths(&mut runtime);
    assert!(says(&runtime, "125%"));
    assert!(
        asked.iter().all(|width| *width < whole),
        "{asked:?} {whole}"
    );
    assert!(!asked.is_empty());
    for _ in 0..5 {
        runtime.click("zoom-in");
        settle(&mut runtime);
        widths(&mut runtime);
    }
    assert!(says(&runtime, "200%"), "no further than twice as large");
    runtime.click("zoom-reset");
    settle(&mut runtime);
    assert!(says(&runtime, "100%"));
    widths(&mut runtime);
    runtime.click("zoom-out");
    settle(&mut runtime);
    assert!(says(&runtime, "75%"));
    let asked = widths(&mut runtime);
    assert!(
        asked.iter().all(|width| *width >= whole),
        "{asked:?} {whole}"
    );
    // Closed and opened again, it is as it was at first.
    runtime.click("close-page");
    settle(&mut runtime);
    runtime.click("enlarge");
    settle(&mut runtime);
    assert!(says(&runtime, "100%"));
}
