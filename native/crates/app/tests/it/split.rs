//! Threads side by side: opened and closed with keys and menus, and which one has the keyboard.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::pages::Page;
use talia_native::app::{App, PaneId};
use talia_native_client::Action;

use crate::threads::choose;
use crate::window::{actions, main_of, stops_of};
use crate::{scene, settle};

fn key(runtime: &mut Runtime<App>, key: Key, alt: bool, shift: bool) {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        alt,
        shift,
    };
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn types(runtime: &mut Runtime<App>, words: &str) {
    runtime.key(KeyEvent::from(Key::Text(words.to_owned())));
    settle(runtime);
}

/// `layout.focusLeft` and the others: ⌥⌘ and an arrow on a Mac, Alt, Shift and it elsewhere.
fn go(runtime: &mut Runtime<App>, key: Key) {
    let mac = cfg!(target_os = "macos");
    let mods = Mods {
        cmd: mac,
        logo: mac,
        shift: !mac,
        alt: true,
        ctrl: false,
    };
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

/// The path of what stands in a pane under this path of its own.
pub fn inside(runtime: &Runtime<App>, pane: PaneId, path: &str) -> String {
    let place = main_of(runtime).pane_ref(pane).expect("a pane").place();
    let (inside, end) = (format!("pane:{place}/"), format!("/{path}"));
    let elements = runtime.elements();
    let is_it = |found: &&str| found.contains(&inside) && found.ends_with(&end);
    let found = { elements.iter().map(|one| &*one.path) }.find(is_it);
    found.unwrap_or_else(|| panic!("no {path}")).to_owned()
}

fn rect(runtime: &Runtime<App>, path: &str) -> [f32; 4] {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| &*one.path == path);
    found.unwrap_or_else(|| panic!("no {path}")).rect
}

fn click(runtime: &mut Runtime<App>, pane: PaneId, path: &str) {
    let path = inside(runtime, pane, path);
    runtime.click(&path);
    settle(runtime);
}

/// Whether what has the keyboard stands in this pane.
fn has_focus(runtime: &Runtime<App>, pane: PaneId) -> bool {
    let place = main_of(runtime).pane_ref(pane).expect("a pane").place();
    let elements = runtime.elements();
    let focused = elements.iter().find(|one| one.focused);
    focused.is_some_and(|one| one.path.contains(&format!("pane:{place}/")))
}

fn threads(runtime: &Runtime<App>) -> Vec<Option<&str>> {
    let main = main_of(runtime);
    let panes = main.panes().into_iter();
    panes
        .filter_map(|pane| Some(main.pane_ref(pane)?.thread()))
        .collect()
}

fn pane_of(runtime: &Runtime<App>, thread: &str) -> PaneId {
    main_of(runtime).pane_of(thread).expect("a pane")
}

fn written(runtime: &Runtime<App>, thread: &str) -> String {
    let pane = main_of(runtime).pane_ref(pane_of(runtime, thread));
    pane.expect("a pane").draft.text.to_string()
}

/// Presses the right button on the shown tab of the pane with the keyboard.
pub(crate) fn tab_menu(runtime: &mut Runtime<App>, entry: &str) {
    let main = main_of(runtime);
    let shown = main.tab_pane().and_then(|pane| pane.active.clone());
    let path = inside(
        runtime,
        main.pane(),
        &format!("thread-tab:{}", shown.expect("a tab")),
    );
    let [x, y, w, h] = rect(runtime, &path);
    runtime.secondary_down(x + w / 2.0, y + h / 2.0);
    runtime.secondary_up(x + w / 2.0, y + h / 2.0);
    settle(runtime);
    choose(runtime, entry);
    assert!(main_of(runtime).row_menu().is_none(), "the menu goes");
}

#[test]
fn a_second_thread_is_opened_beside_and_each_has_its_own_field() {
    let mut runtime = scene("tools");
    runtime.click("message");
    types(&mut runtime, "left");
    key(&mut runtime, Key::Command('\\'), false, false);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    let new = main_of(&runtime).pane();
    assert!(has_focus(&runtime, new));
    runtime.click("t3/card");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pane(), new);
    assert_eq!(threads(&runtime), [Some("t1"), Some("t3")]);
    let left = pane_of(&runtime, "t1");
    // They stand beside each other, not over each other.
    let [x, y, w, _] = rect(&runtime, &inside(&runtime, left, "message"));
    let [other, level, _, _] = rect(&runtime, &inside(&runtime, new, "message"));
    assert!(x + w < other && y.max(level) > 0.0, "{x} {w} {other}");
    click(&mut runtime, new, "message");
    types(&mut runtime, "right");
    click(&mut runtime, left, "message");
    assert_eq!(main_of(&runtime).thread_id(), Some("t1"));
    types(&mut runtime, " and more");
    assert_eq!(written(&runtime, "t1"), "left and more");
    assert_eq!(written(&runtime, "t3"), "right");
}

#[test]
fn the_keyboard_goes_from_pane_to_pane_and_stays_at_the_edge() {
    let mut runtime = scene("beside-two");
    let [left, right, below] = ["t1", "t3", "t4"].map(|id| pane_of(&runtime, id));
    for (direction, there) in [
        (Key::Right, right),
        (Key::Down, below),
        (Key::Down, below),
        (Key::Up, right),
        (Key::Left, left),
        (Key::Left, left),
    ] {
        go(&mut runtime, direction.clone());
        assert_eq!(main_of(&runtime).pane(), there, "{direction:?}");
        assert!(has_focus(&runtime, there), "{direction:?}");
    }
    assert!(
        actions(&runtime)
            .iter()
            .any(|action| matches!(action, Action::OnScreen(all) if all.len() == 3))
    );
}

/// What is under the pointer does not move away before the button is let go.
#[test]
fn the_side_panel_follows_a_press_once_it_is_over() {
    the_side_panel_follows_after(|runtime, [x, y]| runtime.pointer_up(x, y));
}

/// Nothing tells the app then that the button was let go: the next move in the window does.
#[test]
fn the_side_panel_follows_a_press_that_ends_outside_the_window() {
    the_side_panel_follows_after(|runtime, [x, y]| {
        runtime.pointer_move(-40.0, -40.0);
        runtime.pointer_up(-40.0, -40.0);
        runtime.pointer_leave();
        settle(runtime);
        runtime.pointer_move(x, y);
    });
}

#[test]
fn the_side_panel_follows_a_press_when_another_window_comes_to_the_front() {
    the_side_panel_follows_after(|runtime, _| runtime.window_focus(false));
}

fn the_side_panel_follows_after(ends: impl Fn(&mut Runtime<App>, [f32; 2])) {
    let mut runtime = scene("beside-two");
    runtime.update(|app, _| app.main_mut().expect("a server").open_diff());
    settle(&mut runtime);
    let of_the_panel = |runtime: &Runtime<App>| {
        let panel = main_of(runtime).layout().and_then(|layout| layout.panel());
        panel.and_then(|panel| Some(panel.thread()?.thread.clone()))
    };
    assert_eq!(of_the_panel(&runtime).as_deref(), Some("t1"));
    let right = pane_of(&runtime, "t3");
    let field = inside(&runtime, right, "message");
    let [x, y, width, height] = rect(&runtime, &field);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    settle(&mut runtime);
    runtime.pointer_down(x, y);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pane(), right);
    assert_eq!(of_the_panel(&runtime).as_deref(), Some("t1"), "it moved");
    let [left, _, wide, _] = rect(&runtime, &field);
    assert_eq!([left + wide / 2.0, wide], [x, width], "the field moved");
    ends(&mut runtime, [x, y]);
    settle(&mut runtime);
    assert_ne!(of_the_panel(&runtime).as_deref(), Some("t1"), "it stayed");
}

#[test]
fn a_press_in_a_pane_gives_it_the_keyboard_and_still_does_its_work() {
    let mut runtime = scene("beside-streaming");
    let right = pane_of(&runtime, "t3");
    assert_ne!(main_of(&runtime).pane(), right);
    click(&mut runtime, right, "stop");
    assert_eq!(main_of(&runtime).pane(), right);
    assert_eq!(stops_of(&runtime, "t3").len(), 1);
}

#[test]
fn the_last_tab_of_a_pane_takes_the_pane_along() {
    let mut runtime = scene("beside-streaming");
    let left = pane_of(&runtime, "t1");
    let right = pane_of(&runtime, "t3");
    click(&mut runtime, right, "message");
    key(&mut runtime, Key::Command('w'), false, false);
    assert_eq!(main_of(&runtime).panes(), [left]);
    assert!(has_focus(&runtime, left));
    // It comes back beside the one that is left, which stays.
    key(&mut runtime, Key::Command('t'), false, true);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    assert_eq!(threads(&runtime), [Some("t1"), Some("t3")]);
}

#[test]
fn an_empty_side_is_put_beside_and_below_from_the_menu_of_a_conversation() {
    for (entry, beside) in [("Split right", true), ("Split down", false)] {
        let mut runtime = scene("tabs");
        let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
        let before = main_of(&runtime).tab_pane().expect("tabs").tabs.len();
        tab_menu(&mut runtime, entry);
        assert_eq!(main_of(&runtime).panes().len(), 2, "{entry}");
        let stayed = pane_of(&runtime, &thread);
        let new = main_of(&runtime).pane();
        assert_ne!(new, stayed, "{entry}");
        let corner = |pane: PaneId| {
            let main = main_of(&runtime);
            let place = main.pane_ref(pane).expect("a pane").place();
            let frames = main.pane_frames();
            let found = frames.iter().find(|one| one.pane == place);
            let frame = found.expect("its frame").frame;
            (frame.left, frame.top)
        };
        let ((x, y), (to, down)) = (corner(stayed), corner(new));
        assert_eq!((to > x, down > y), (beside, !beside), "{entry}");
        assert!(runtime.find("new-tab-list").is_some(), "{entry}");
        // A thread chosen in the list comes there, and the first keeps its tabs.
        runtime.click("t3/card");
        settle(&mut runtime);
        assert_eq!(pane_of(&runtime, "t3"), new, "{entry}");
        assert_eq!(main_of(&runtime).panes().len(), 2, "{entry}");
        let count = main_of(&runtime).with_pane(stayed, |main| {
            main.tab_pane().map_or(0, |pane| pane.tabs.len())
        });
        assert_eq!(count, Some(before), "{entry}");
    }
}

#[test]
fn what_streams_beside_leaves_the_field_and_its_caret_alone() {
    let mut runtime = scene("beside-streaming");
    let left = pane_of(&runtime, "t1");
    click(&mut runtime, left, "message");
    types(&mut runtime, "ab");
    runtime.key(KeyEvent::from(Key::Left));
    for round in 0..3 {
        let changed = move |app: &mut App, _: &mut rune::Tx| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let mut beside = (*view.beside).clone();
            let one = beside.get_mut("t3").expect("the right thread");
            let thread = std::sync::Arc::make_mut(&mut one.thread);
            thread.items = thread.items[..thread.items.len() - 1].into();
            view.beside = beside.into();
            main.show_at_once(view);
        };
        runtime.update(changed);
        settle(&mut runtime);
        types(&mut runtime, &round.to_string());
    }
    assert_eq!(written(&runtime, "t1"), "a012b");
    assert!(has_focus(&runtime, left));
}

#[test]
fn the_choices_under_a_narrow_field_do_not_lie_on_each_other() {
    let runtime = scene("beside-streaming");
    for thread in ["t1", "t3"] {
        let pane = pane_of(&runtime, thread);
        let mut end = 0.0;
        for choice in ["branch", "model", "effort", "access"] {
            let place = main_of(&runtime).pane_ref(pane).expect("a pane").place();
            let (inside, last) = (format!("pane:{place}/"), format!("/{choice}"));
            let elements = runtime.elements();
            let found = elements
                .iter()
                .find(|one| one.path.contains(&inside) && one.path.ends_with(&last));
            // Not every thread has a branch or an effort.
            let Some(found) = found else { continue };
            assert!(found.accessible_name.is_some(), "{choice}");
            let [x, _, w, _] = found.rect;
            assert!(x >= end, "{thread} {choice}: {x} before {end}");
            end = x + w;
        }
        assert!(end > 0.0);
    }
}

#[test]
fn the_rows_of_each_pane_scroll_by_themselves() {
    let mut runtime = scene("beside-streaming");
    let key = |runtime: &Runtime<App>, thread| {
        let pane = pane_of(runtime, thread);
        main_of(runtime).with_pane(pane, |main| main.scroll_key())
    };
    let [left, right] = ["t1", "t3"].map(|id| key(&runtime, id).expect("a key"));
    let pinned = |runtime: &Runtime<App>| [&left, &right].map(|key| runtime.scroll_pinned(key));
    assert_eq!(pinned(&runtime), [Some(true), Some(true)]);
    // A row that is opened stays where it is, and the other thread goes on following its end.
    runtime.update(|app, tx| {
        talia_native::rows::hold(app, tx);
    });
    settle(&mut runtime);
    assert_eq!(pinned(&runtime), [Some(false), Some(true)]);
}

/// How many message fields are drawn.
fn fields(runtime: &Runtime<App>) -> usize {
    let elements = runtime.elements();
    let fields = { elements.iter() }.filter(|one| one.path.ends_with("/message"));
    fields.count()
}

#[test]
fn a_pane_fills_the_window_until_every_pane_is_asked_for() {
    let mut runtime = scene("beside-streaming");
    assert_eq!(fields(&runtime), 2);
    let front = main_of(&runtime).pane();
    let [_, _, half, _] = rect(&runtime, &inside(&runtime, front, "message"));
    tab_menu(&mut runtime, "Fill the window");
    assert_eq!(fields(&runtime), 1);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    let [_, _, whole, _] = rect(&runtime, &inside(&runtime, front, "message"));
    assert!(whole > half, "{whole} > {half}");
    // The other pane has not filled anything: the keyboard goes there, and both are shown.
    go(&mut runtime, Key::Right);
    assert_ne!(main_of(&runtime).pane(), front);
    assert_eq!(fields(&runtime), 2);
    // Back in the one that fills.
    go(&mut runtime, Key::Left);
    assert_eq!(fields(&runtime), 1);
    tab_menu(&mut runtime, "Show every pane");
    assert_eq!(fields(&runtime), 2);
    key(&mut runtime, Key::Text("f".to_owned()), true, false);
    assert_eq!(fields(&runtime), 1);
    key(&mut runtime, Key::Text("f".to_owned()), true, false);
    assert_eq!(fields(&runtime), 2);
}

#[test]
fn from_a_page_the_keyboard_goes_to_the_pane_beside_it() {
    let mut runtime = scene("beside-streaming");
    let front = main_of(&runtime).pane();
    runtime.update(|app, _| app.main_mut().expect("main").open_page(Page::Issues));
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!((main.pane(), main.page()), (front, Some(Page::Issues)));
    go(&mut runtime, Key::Right);
    let main = main_of(&runtime);
    assert_ne!(main.pane(), front);
    assert_eq!(main.page(), None);
    go(&mut runtime, Key::Left);
    key(&mut runtime, Key::Text("f".to_owned()), true, false);
    let main = main_of(&runtime);
    assert_eq!((main.pane(), main.page()), (front, Some(Page::Issues)));
    assert!(main.is_filled());
}
