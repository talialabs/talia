//! The preview browser in the panel: what its controls send, and one page from the real server's
//! browser.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

use rune::{Env, Key, KeyEvent, MagnifyEvent, Mods, PointerButton, Runtime, WheelEvent};
use serde_json::{Value, json};
use talia_native::app::{App, Server, poll};
use talia_native::menu;
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::browser::stream::{SET_UP_THE_HOST, Seen};
use talia_native_client::browser_settings::address_for;
use talia_native_client::shortcuts;
use talia_native_client::window_frame::Zoom;
use talia_native_client::{Action, Event, NOT_CONNECTED, NOT_REACHED, News, Refusal, Store};
use talia_native_testing::{Home, Server as Talia, ask};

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
    let asked = lists(&runtime);
    assert_eq!(asked.len(), before + 2);

    // One that never reached the server was not turned down: the next change asks again.
    let number = asked[before + 1];
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Err(Refusal {
                tag: NOT_REACHED.to_owned(),
                text: NOT_CONNECTED.to_owned(),
            }),
        });
    });
    changes(&mut runtime);
    assert_eq!(lists(&runtime).len(), before + 3);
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

/// The list of a `<select>` takes Escape, on the page and beside it, and the page gets none of it.
#[test]
fn escape_closes_the_list_of_the_page_and_is_not_sent_to_it() {
    let choices = json!({"type": "selectMenu", "id": "s1", "selectedIndex": 0,
        "x": 10, "y": 10, "width": 80, "height": 20,
        "options": [{"label": "Oil", "disabled": false}, {"label": "Gas", "disabled": false}]});
    let open = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| !one.exiting && one.key.as_deref() == Some("browser-options"))
    };
    for from in ["browser-page", "message"] {
        let mut runtime = scene("browser");
        runtime.click(from);
        settle(&mut runtime);
        say(&mut runtime, Seen::Said(choices.clone()));
        assert!(open(&runtime), "{from}");
        let before = told(&runtime);
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(!open(&runtime), "{from}");
        assert_eq!(told(&runtime), before, "{from}");
    }
    // With no list open it is the page's.
    let mut runtime = scene("browser");
    runtime.click("browser-page");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    let sent = told(&runtime);
    assert!(sent.iter().any(|one| one["key"] == "Escape"), "{sent:?}");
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

/// As Chromium tells a page: `deltaY` is a hundred times the logarithm, and Control is held.
#[test]
fn a_pinch_is_one_wheel_with_control_for_the_page() {
    let mut runtime = scene("browser");
    let (x, y) = runtime.find("browser-page").expect("the page");
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    let mut heard = 0;
    let mut wheel = |runtime: &mut Runtime<App>| {
        settle(runtime);
        let all: Vec<Value> = { told(runtime).into_iter() }
            .filter(|message| message["type"] == "wheel")
            .collect();
        let new = all[heard..].to_vec();
        heard = all.len();
        new
    };
    for scale in [1.05_f32, 0.9] {
        runtime.magnify_event(MagnifyEvent::new(scale - 1.0).at(x, y));
        let sent = wheel(&mut runtime);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["modifiers"], 2);
        assert_eq!(sent[0]["deltaX"].as_f64(), Some(0.0));
        let by = sent[0]["deltaY"].as_f64().expect("a number");
        let chromiums = -100.0 * f64::from(scale).ln();
        assert!((by - chromiums).abs() < 0.01, "{by} {chromiums}");
        assert!(sent[0]["x"].as_f64() > Some(0.0) && sent[0]["y"].as_f64() > Some(0.0));
    }
    // Its beginning and its end move nothing.
    runtime.magnify_event(MagnifyEvent::new(0.0).at(x, y));
    assert_eq!(wheel(&mut runtime), Vec::<Value>::new());

    // The wheel with Control: off a Mac Rune makes a pinch of it, a notch or so many points.
    for (points, ticks, by) in [(120.0, Some(1.0), -120.0), (-30.0, None, 30.0)] {
        assert!(runtime.pinch_wheel(x, y, points, ticks));
        let sent = wheel(&mut runtime);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["modifiers"], 2);
        let went = sent[0]["deltaY"].as_f64().expect("a number");
        assert!((went - by).abs() < 0.01, "{went}");
    }
    // On a Mac it comes as it is, and with Command everywhere.
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    let logo = Mods {
        logo: true,
        ..Mods::default()
    };
    for (mods, bits) in [(ctrl, 2), (logo, 4)] {
        runtime.wheel_event(WheelEvent::new(0.0, 12.0).at(x, y).mods(mods));
        let sent = wheel(&mut runtime);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["modifiers"], bits);
        assert_eq!(sent[0]["deltaY"].as_f64(), Some(-12.0));
    }
}

/// The zooms that the server was asked to give a page, one after the other.
pub(crate) fn page_zooms(runtime: &Runtime<App>) -> Vec<f64> {
    let zoom = |action: &Action| match action {
        Action::Call { call, .. } if call.method == "preview.adjust" => {
            call.payload["zoomFactor"].as_f64()
        }
        _ => None,
    };
    actions(runtime).iter().filter_map(zoom).collect()
}

/// ⌘ on a Mac and Ctrl elsewhere, with this sign.
pub(crate) fn press_with_command(runtime: &mut Runtime<App>, sign: char) {
    let mac = cfg!(target_os = "macos");
    runtime.key(KeyEvent {
        key: Key::Command(sign),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        },
    });
    settle(runtime);
}

/// `preview.zoomIn`, `zoomOut` and `resetZoom` while the page or its address has the keyboard.
/// From the message field the same keys are the window's.
#[test]
fn the_zoom_keys_are_the_pages_while_the_browser_has_the_keyboard() {
    let mut runtime = scene("browser");
    let window = |runtime: &Runtime<App>| runtime.state.window_frame.zoom();
    for place in ["browser-page", "browser-address"] {
        let before = page_zooms(&runtime).len();
        runtime.click(place);
        settle(&mut runtime);
        for sign in ['=', '+', '-', '0'] {
            press_with_command(&mut runtime, sign);
        }
        let asked = page_zooms(&runtime).split_off(before);
        assert_eq!(asked, [1.1, 1.1, 0.9, 1.0], "{place}");
        assert_eq!(window(&runtime), 1.0, "{place}");
    }
    // The page itself gets none of them.
    let keys = { told(&runtime).into_iter() }.filter(|message| message["type"] == "key");
    let signs: Vec<Value> = keys
        .filter(|key| ["=", "+", "-", "0"].iter().any(|sign| key["key"] == *sign))
        .collect();
    assert_eq!(signs, Vec::<Value>::new());

    let before = page_zooms(&runtime).len();
    runtime.click("message");
    settle(&mut runtime);
    press_with_command(&mut runtime, '=');
    assert!(window(&runtime) > 1.0);
    press_with_command(&mut runtime, '0');
    assert_eq!(window(&runtime), 1.0);
    assert_eq!(page_zooms(&runtime).len(), before);
}

/// A press on "Zoom In" in the menu bar is for the window wherever the keyboard is, as in
/// `DesktopApplicationMenu.ts`. Its key asks what has the keyboard first.
#[test]
fn the_menu_bars_zoom_is_the_windows_also_over_a_page() {
    let mut runtime = scene("browser");
    runtime.click("browser-page");
    settle(&mut runtime);
    let items = menu::items(true, false, shortcuts::defaults());
    for (title, steps) in [("Zoom In", 1), ("Actual Size", 0), ("Zoom Out", -1)] {
        let item = { items.iter() }.find(|item| item.title() == title);
        let item = item.expect("an entry");
        assert!(item.is_keys_first(), "{title}");
        runtime.update(|app, tx| assert!(item.invoke(app, tx), "{title} is off"));
        settle(&mut runtime);
        let now = runtime.state.window_frame.zoom();
        assert_eq!(now, Zoom::new(steps).factor(), "{title}");
    }
    assert_eq!(page_zooms(&runtime), Vec::<f64>::new());
}

#[test]
fn the_users_own_key_zooms_the_page() {
    let mut runtime = scene("browser");
    let own = json!({"command": "preview.zoomIn", "shortcut": {"key": "e", "metaKey": false,
        "ctrlKey": false, "shiftKey": false, "altKey": false, "modKey": true}});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({ "keybindings": [own] }));
    });
    runtime.click("browser-page");
    settle(&mut runtime);
    press_with_command(&mut runtime, 'e');
    assert_eq!(page_zooms(&runtime), [1.1]);
    assert_eq!(runtime.state.window_frame.zoom(), 1.0);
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

/// Serves `/one` and `/two`, and counts how often each was asked for.
fn two_pages() -> (u16, Arc<[AtomicUsize; 2]>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let asked = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let count = asked.clone();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { continue };
            let count = count.clone();
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let read = socket.read(&mut request).unwrap_or(0);
                let path = String::from_utf8_lossy(&request[..read]);
                let path = path.split_whitespace().nth(1).unwrap_or_default();
                let at = ["/one", "/two"].iter().position(|one| *one == path);
                if let Some(at) = at {
                    count[at].fetch_add(1, Ordering::SeqCst);
                }
                let title = at.map_or("No page", |at| PAGES[at]);
                let page = format!("<!doctype html><title>{title}</title>");
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\
                     Cache-Control: no-store\r\nConnection: close\r\n\r\n{page}",
                    page.len()
                );
            });
        }
    });
    (port, asked)
}

const PAGES: [&str; 2] = ["Page one", "Page two"];

/// The pages' tabs as they stand: the server's id of each, and its title.
fn pages(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let Some(main) = runtime.state.main() else {
        return Vec::new();
    };
    let thread = main.thread_id().unwrap_or_default();
    let tabs = beside::tabs(runtime).into_iter();
    tabs.filter_map(|surface| {
        let tab = surface.strip_prefix("browser:")?;
        Some((tab.to_owned(), main.browser_title(thread, tab)))
    })
    .collect()
}

fn titled(tabs: &[(String, String)]) -> bool {
    tabs.iter().map(|(_, title)| title.as_str()).eq(PAGES)
}

/// The web app forgets a page's tab with the server's run. Here it opens again, tried against a
/// server that is taken away and started again.
#[test]
fn pages_come_back_once_after_a_real_server_is_started_again() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    // Without a browser here the server would download one.
    if !home.browser() {
        eprintln!("no chrome-headless-shell here: skipped");
        return;
    }
    let (port, asked) = two_pages();
    let asked = move || asked.each_ref().map(|one| one.load(Ordering::SeqCst));
    let (server, session, link) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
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
    for (path, title) in ["one", "two"].iter().zip(PAGES) {
        let url = format!("http://localhost:{port}/{path}");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.new_browser_tab(Some(url));
        });
        until(&mut runtime, "the page's title", |runtime| {
            pages(runtime).iter().any(|(_, one)| one == title)
        });
    }
    let before = pages(&runtime);
    assert!(titled(&before), "{before:?}");
    assert_eq!(asked(), [1, 1]);
    let (tabs, shown) = (beside::tabs(&runtime), beside::shown(&runtime));

    let at = server.port();
    tokio.block_on(server.kill());
    let server = tokio.block_on(Talia::start(&home, at));
    let lost = |tab: &str| before.iter().any(|(one, _)| one == tab);
    until(&mut runtime, "both pages again", |runtime| {
        let now = pages(runtime);
        titled(&now) && !now.iter().any(|(tab, _)| lost(tab))
    });
    settle(&mut runtime);

    // Each where it stood, and the one that was looked at is looked at.
    let after = pages(&runtime);
    let renamed = |surfaces: &[String]| -> Vec<String> {
        let new = |surface: &String| {
            let old = surface.strip_prefix("browser:");
            let at = before.iter().position(|(tab, _)| Some(tab.as_str()) == old);
            at.map_or_else(|| surface.clone(), |at| format!("browser:{}", after[at].0))
        };
        surfaces.iter().map(new).collect()
    };
    assert_eq!(beside::tabs(&runtime), renamed(&tabs));
    assert_eq!(beside::shown(&runtime), renamed(&shown));
    // The server has those two and no other, and each page was asked for once more.
    let list = json!({"threadId": "one"});
    let list = tokio.block_on(ask(&session, "preview.list", &list));
    let mut sessions: Vec<_> = { list["sessions"].as_array().expect("sessions").iter() }
        .map(|one| one["tabId"].as_str().expect("an id").to_owned())
        .collect();
    let mut ours: Vec<_> = after.iter().map(|(tab, _)| tab.clone()).collect();
    sessions.sort();
    ours.sort();
    assert_eq!(sessions, ours, "{list}");
    assert_eq!(asked(), [2, 2]);
    drop(runtime);
    tokio.block_on(server.kill());
}
