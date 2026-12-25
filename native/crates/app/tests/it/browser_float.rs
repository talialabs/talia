//! The browser floating over the chat.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::{App, Server};
use talia_native_client::Action;
use talia_native_client::tabs::Where;

use crate::{scene, settle};

fn actions(runtime: &Runtime<App>) -> &[Action] {
    let main = runtime.state.main().expect("the main screen");
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    actions
}

fn told(runtime: &Runtime<App>, kind: &str) -> usize {
    let of_kind = |action: &&Action| match action {
        Action::Tell { message, .. } => message.contains(&format!("\"{kind}\"")),
        _ => false,
    };
    actions(runtime).iter().filter(of_kind).count()
}

/// How many sockets were opened, and how many closed.
fn sockets(runtime: &Runtime<App>) -> [usize; 2] {
    [true, false].map(|open| {
        let kind = |action: &&Action| match action {
            Action::Watch { .. } => open,
            Action::Unwatch { .. } => !open,
            _ => false,
        };
        actions(runtime).iter().filter(kind).count()
    })
}

/// Sockets opened and not closed since.
fn watched(runtime: &Runtime<App>) -> usize {
    let [opened, closed] = sockets(runtime);
    opened - closed
}

/// The player's left, top, width and height.
fn player(runtime: &Runtime<App>) -> Option<[f32; 4]> {
    let found = { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some("browser-float"))?;
    Some(found.rect)
}

fn drag(runtime: &mut Runtime<App>, key: &str, by: (f32, f32)) {
    let (x, y) = runtime.find(key).unwrap_or_else(|| panic!("no {key}"));
    runtime.pointer_down(x, y);
    runtime.pointer_move(x + by.0, y + by.1);
    runtime.pointer_up(x + by.0, y + by.1);
    settle(runtime);
}

/// ⌥⌘B, or Alt+Ctrl+B elsewhere: what stands beside the conversation goes or comes back.
fn side_pane(runtime: &mut Runtime<App>) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: true,
        ctrl: !mac,
        logo: mac,
        alt: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('b'),
        mods,
    });
}

#[test]
fn the_page_floats_over_the_chat_and_goes_back_into_the_panel() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    let sizes = told(&runtime, "resize");
    runtime.click("browser-float-button");
    settle(&mut runtime);
    // The panel went; one socket is open, and the page keeps its size.
    assert!(runtime.find("browser-address").is_none());
    assert_eq!(watched(&runtime), 1);
    assert_eq!(told(&runtime, "resize"), sizes);
    let [x, y, width, height] = player(&runtime).expect("the player");
    assert_eq!((width, height), (320.0, 200.0));

    // It takes the pointer as the panel's page does.
    let before = told(&runtime, "mouse");
    runtime.click("browser-page");
    assert!(told(&runtime, "mouse") > before);

    drag(&mut runtime, "float-move", (-100.0, 60.0));
    let [moved_x, moved_y, ..] = player(&runtime).expect("the player");
    assert_eq!((moved_x, moved_y), (x - 100.0, y + 60.0));
    // A corner sizes it, in the picture's shape, and the far corner stays.
    drag(&mut runtime, "float-southwest", (-64.0, 40.0));
    let [left, top, wide, high] = player(&runtime).expect("the player");
    assert_eq!((wide, high), (384.0, 240.0));
    assert_eq!((left + wide, top), (moved_x + width, moved_y));
    // Nothing takes it over the message field.
    drag(&mut runtime, "float-move", (0.0, 4_000.0));
    let [_, low, _, high] = player(&runtime).expect("the player");
    let field = { runtime.elements().into_iter() }
        .find(|element| element.key.as_deref() == Some("float-under"))
        .expect("the message field");
    assert!(low + high <= field.rect[1], "{low} {high} {:?}", field.rect);

    runtime.click("float-dock");
    settle(&mut runtime);
    assert!(player(&runtime).is_none());
    assert!(runtime.find("browser-address").is_some());
    assert!(height > 0.0);
}

/// Among the tabs of its thread the page covers the conversation, which comes back under it.
#[test]
fn a_page_moved_to_a_tab_floats_over_the_chat_too() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    runtime.click("to-tab");
    settle(&mut runtime);
    assert!(runtime.find("browser-address").is_some());
    assert!(runtime.find("message").is_none(), "the page covers it");
    assert_eq!(watched(&runtime), 1);
    let before = sockets(&runtime);
    runtime.click("browser-float-button");
    settle(&mut runtime);
    assert!(player(&runtime).is_some(), "the player");
    assert!(runtime.find("browser-address").is_none());
    assert!(runtime.find("message").is_some(), "the conversation");
    // The same socket goes on: the picture stays, and so does who steers the page.
    assert_eq!(sockets(&runtime), before);
}

#[test]
fn a_page_moved_below_the_chat_floats_over_it_and_keeps_its_picture() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let panel = main.layout().and_then(|layout| layout.panel());
        let page = panel.and_then(|panel| panel.active.clone());
        main.move_windows(&[page.expect("the page's tab")], Where::Below);
    });
    settle(&mut runtime);
    assert!(runtime.find("browser-address").is_some());
    assert!(runtime.find("message").is_some(), "the page is below it");
    assert_eq!(watched(&runtime), 1);
    let before = sockets(&runtime);
    runtime.click("browser-float-button");
    settle(&mut runtime);
    assert!(player(&runtime).is_some(), "the player");
    assert!(runtime.find("browser-address").is_none());
    assert!(runtime.find("message").is_some(), "the conversation");
    // The same socket goes on, though the pane it was in has closed.
    assert_eq!(sockets(&runtime), before);
}

#[test]
fn closing_the_panel_floats_the_page_and_closing_the_player_ends_it() {
    let mut runtime = scene("browser");
    settle(&mut runtime);
    side_pane(&mut runtime);
    settle(&mut runtime);
    assert!(player(&runtime).is_some());
    runtime.click("float-close");
    settle(&mut runtime);
    assert!(player(&runtime).is_none());
    // Its socket goes with it.
    assert_eq!(watched(&runtime), 0);
    // Opened again, the panel has the tab.
    side_pane(&mut runtime);
    settle(&mut runtime);
    assert!(runtime.find("browser-address").is_some());
    assert!(player(&runtime).is_none());
}
