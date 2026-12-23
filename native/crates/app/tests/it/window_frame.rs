//! The window itself: where it was, how large it draws, and holding ⌘Q to quit.

use std::cell::Cell;

use rune::{
    Env, Key, KeyEvent, Mods, QuitKeyEvent, QuitKeyResponse, Runtime, Shell, WindowPlacement,
    clipboard,
};
use talia_native::app::App;
use talia_native::app::window_frame::{placed, placement};
use talia_native::{SIZE, host_with, scenes};
use talia_native_client::Store;
use talia_native_client::time::Millis;
use talia_native_client::window_frame::{Frame, Zoom};

use crate::window::main_of;
use crate::{FRAME, settle};

thread_local! {
    static NOW: Cell<Millis> = const { Cell::new(scenes::NOW) };
}

fn clock() -> Millis {
    NOW.get()
}

/// The app as it starts with what `store` keeps, on an open thread.
fn start(store: &Store) -> Runtime<App> {
    NOW.set(scenes::NOW);
    let host = host_with(store.clone(), clock);
    let mut runtime = host.headless_runtime(SIZE, Env::new(false, 1.0));
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "tools")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);
    runtime
}

fn pass(runtime: &mut Runtime<App>, millis: Millis) {
    NOW.set(NOW.get() + millis);
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    settle(runtime);
}

fn press(runtime: &mut Runtime<App>, letter: &str) {
    let mut event = KeyEvent::from(Key::Text(letter.to_owned()));
    event.mods = Mods {
        cmd: true,
        ..Mods::NONE
    };
    runtime.key(event);
    pass(runtime, 0);
}

fn hint(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|element| element.key.as_deref() == Some("quit-hint"))
        .and_then(|element| element.label)
}

#[test]
fn zoom_goes_up_and_down_and_is_still_there_after_a_restart() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("app"));
    let mut runtime = start(&store);
    assert_eq!(runtime.state.window_frame.zoom(), 1.0);
    press(&mut runtime, "=");
    press(&mut runtime, "+");
    assert_eq!(runtime.state.window_frame.zoom(), 1.2);
    assert_eq!(start(&store).state.window_frame.zoom(), 1.2);
    press(&mut runtime, "-");
    assert_eq!(store.window().zoom, Zoom::new(1));
    press(&mut runtime, "0");
    assert_eq!(store.window().zoom, Zoom::default());
}

#[test]
fn a_tap_on_command_q_keeps_the_app_and_holding_it_quits() {
    let folder = tempfile::tempdir().expect("a folder");
    let mut runtime = start(&Store::new(folder.path().join("app")));
    let pressed = runtime.quit_key(QuitKeyEvent::Pressed);
    assert_eq!(pressed, QuitKeyResponse::Consume);
    pass(&mut runtime, 0);
    assert_eq!(hint(&runtime).as_deref(), Some("Hold ⌘Q to quit"));
    pass(&mut runtime, 300);
    runtime.quit_key(QuitKeyEvent::Released);
    pass(&mut runtime, 0);
    assert_eq!(hint(&runtime), None);
    assert_eq!(runtime.take_shell_request(), None);

    runtime.quit_key(QuitKeyEvent::Pressed);
    pass(&mut runtime, 1_200);
    assert_eq!(hint(&runtime).as_deref(), Some("Release ⌘Q to quit"));
    assert_eq!(runtime.take_shell_request(), None);
    runtime.quit_key(QuitKeyEvent::Released);
    assert_eq!(runtime.take_shell_request(), Some(Shell::Quit));
}

#[test]
fn where_the_window_was_is_written_once_it_rests() {
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("app"));
    let mut runtime = start(&store);
    let small = Frame {
        position: (40, 60),
        size: (1200, 800),
        scale: 2.0,
        maximized: false,
        full_screen: false,
    };
    let moved = |runtime: &mut Runtime<App>, now: WindowPlacement| {
        runtime.update(|app, tx| {
            placed(app, now, tx);
        });
        pass(runtime, 0);
    };
    moved(&mut runtime, placement(small));
    assert_eq!(store.window().frame, None);
    pass(&mut runtime, 500);
    assert_eq!(store.window().frame, Some(small));
    // Full screen keeps the place that it goes back to.
    let full = WindowPlacement {
        position: (0, 0),
        content_size: (3000, 2000),
        full_screen: true,
        ..placement(small)
    };
    moved(&mut runtime, full);
    pass(&mut runtime, 500);
    let kept = Frame {
        full_screen: true,
        ..small
    };
    assert_eq!(store.window().frame, Some(kept));
}

#[test]
fn a_picture_is_copied_from_its_right_click_menu() {
    let dir = tempfile::tempdir().expect("a directory");
    let store = Store::new(dir.path().join("app"));
    let mut runtime = start(&store);
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let (_, fill) = { scenes::ALL.iter() }
        .find(|(scene, _)| *scene == "sent-pictures")
        .expect("a scene");
    fill(&mut runtime.state);
    settle(&mut runtime);

    let elements = runtime.elements();
    // The lowest one: the thread is shown at its end.
    let found = elements.iter().rfind(|one| {
        let name = one.accessible_name.as_deref();
        name.is_some_and(|name| name.starts_with("Preview "))
    });
    let [x, y, w, h] = found.expect("a picture in a message").rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    runtime.pointer_move(x, y);
    pass(&mut runtime, 0);
    // It is decoded beside the window; the menu offers it from then on.
    let image = main_of(&runtime).armed_picture();
    let image = image.unwrap_or_else(|| panic!("not ready at {x} {y} {w} {h}"));
    image.wait().expect("decoded");
    runtime.secondary_down(x, y);
    runtime.secondary_up(x, y);
    pass(&mut runtime, 0);
    let menu = runtime.popup_menu().expect("a menu");
    assert_eq!(menu.entries().len(), 1, "one entry, as in the web app");
    runtime
        .resolve_popup(Some("copy-image"))
        .expect("the entry");
    pass(&mut runtime, 0);
    assert!(
        board
            .available_formats()
            .iter()
            .any(|one| one == "image/png")
    );
}
