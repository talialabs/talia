//! Tabs, panes and threads arranged with the mouse: pressed, moved and let go as a hand does it,
//! also when it thinks better of it, and with the keys that do the same.

use rune::{Env, Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use serde_json::Value;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main};
use talia_native::{SIZE, host_with};
use talia_native_client::shell::Section;
use talia_native_client::tabs::{Content, Frame, PaneFrame, Tab, Target};
use talia_native_client::{Action, Event, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::threads::{asked, choose};
use crate::window::{actions, main_of};
use crate::{scene, scene_in, settle};

pub(crate) type Point = [f32; 2];

/// What a tab shows: the thread's id, "file:" and its path, or "new".
fn shows(tab: &Tab) -> String {
    match &tab.content {
        Content::Chat(Target::Thread(thread)) => thread.thread.clone(),
        Content::Surface { surface, .. } => surface.clone(),
        _ => "new".to_owned(),
    }
}

/// All panes: columns are parted by "|" and panes by "/", the shown tab has a star, and the pane
/// with the keyboard an exclamation mark.
pub(crate) fn order(runtime: &Runtime<App>) -> String {
    let main = main_of(runtime);
    let front = main.pane();
    let pane = |id| {
        main.with_pane(id, |main| {
            let pane = main.tab_pane().expect("tabs");
            let tabs = pane.tabs.iter().map(|tab| {
                let star = if pane.active.as_ref() == Some(&tab.id) {
                    "*"
                } else {
                    ""
                };
                shows(tab) + star
            });
            let end = if id == front { "!" } else { "" };
            tabs.collect::<Vec<_>>().join(" ") + end
        })
        .expect("a pane")
    };
    let columns = main.pane_columns().into_iter().map(|column| {
        let panes: Vec<String> = column.panes.iter().map(|(id, _)| pane(*id)).collect();
        panes.join(" / ")
    });
    columns.collect::<Vec<_>>().join(" | ")
}

fn frames(runtime: &Runtime<App>) -> Vec<PaneFrame> {
    main_of(runtime).pane_frames()
}

/// The pane with a thread's tab, that tab's id, and where it is drawn.
pub(crate) fn tab(runtime: &Runtime<App>, thread: &str) -> (PaneFrame, String, Frame) {
    let main = main_of(runtime);
    let ids = main.panes().into_iter().flat_map(|id| {
        let tabs = main.with_pane(id, |main| {
            let tabs = main.tab_pane().expect("tabs").tabs.iter();
            tabs.map(|tab| (shows(tab), tab.id.clone()))
                .collect::<Vec<_>>()
        });
        tabs.expect("a pane")
    });
    let mut ids = ids;
    let (_, id) = ids.find(|(shown, _)| shown == thread).expect("a tab");
    let is_its = |pane: &PaneFrame| pane.tabs.iter().any(|(tab, _)| *tab == id);
    let pane = frames(runtime).into_iter().find(is_its).expect("a pane");
    let (_, frame) = *{ pane.tabs.iter() }
        .find(|(tab, _)| *tab == id)
        .expect("a tab");
    (pane, id, frame)
}

/// A point of a frame, in shares of its sides.
pub(crate) fn within(frame: Frame, across: f64, down: f64) -> Point {
    let x = frame.left + (frame.right - frame.left) * across;
    let y = frame.top + (frame.bottom - frame.top) * down;
    [x as f32, y as f32]
}

pub(crate) fn on_tab(runtime: &Runtime<App>, thread: &str) -> Point {
    // Beside the sign, which is the cross.
    within(tab(runtime, thread).2, 0.6, 0.5)
}

/// The middle of the element at this path.
pub(crate) fn on(runtime: &Runtime<App>, path: &str) -> Point {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| one.path.ends_with(path));
    let [x, y, w, h] = found.unwrap_or_else(|| panic!("no {path}")).rect;
    [x + w / 2.0, y + h / 2.0]
}

/// The middle of what stands inside something else.
fn on_in(runtime: &Runtime<App>, inside: &str, path: &str) -> Point {
    let elements = runtime.elements();
    let mut found = { elements.iter() }.filter(|one| one.path.contains(inside));
    let found = found.find(|one| one.path.ends_with(path));
    let [x, y, w, h] = found.unwrap_or_else(|| panic!("no {path}")).rect;
    [x + w / 2.0, y + h / 2.0]
}

pub(crate) fn hold(runtime: &mut Runtime<App>, from: Point, to: Point) {
    runtime.pointer_move(from[0], from[1]);
    runtime.pointer_down(from[0], from[1]);
    settle(runtime);
    let middle = [(from[0] + to[0]) / 2.0, (from[1] + to[1]) / 2.0];
    for [x, y] in [middle, to] {
        runtime.pointer_move(x, y);
        settle(runtime);
    }
}

pub(crate) fn drag(runtime: &mut Runtime<App>, from: Point, to: Point) {
    hold(runtime, from, to);
    runtime.pointer_up(to[0], to[1]);
    settle(runtime);
}

fn click(runtime: &mut Runtime<App>, [x, y]: Point, mods: Mods) {
    runtime.physical_input(PhysicalInput::Modifiers(mods));
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.physical_input(PhysicalInput::Modifiers(Mods::default()));
    settle(runtime);
}

/// ⌘ on macOS, Control elsewhere.
fn command() -> Mods {
    Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    }
}

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Mods::default()
    }
}

fn key(runtime: &mut Runtime<App>, key: Key, mods: Mods) {
    runtime.key(KeyEvent { key, mods });
    settle(runtime);
}

fn escape(runtime: &mut Runtime<App>) {
    for pressed in [true, false] {
        runtime.physical_input(PhysicalInput::Key {
            key: PhysicalKeyCode::Escape,
            mods: Mods::default(),
            pressed,
            repeat: false,
            text: None,
            consumed_mods: Mods::default(),
        });
    }
    settle(runtime);
}

/// The words over the panes that say what a drop does.
fn said(runtime: &Runtime<App>, at: &str) -> Option<String> {
    let elements = runtime.elements();
    let is_it = |path: &str| path.contains(&format!("drag-overlay/{at}"));
    let found = { elements.iter() }.find(|one| is_it(&one.path) && one.role == "status");
    found.and_then(|one| one.accessible_name.clone())
}

fn pill(runtime: &Runtime<App>) -> Option<String> {
    said(runtime, "drop-pill")
}

fn picked(runtime: &Runtime<App>) -> Vec<String> {
    let main = main_of(runtime);
    let tabs = main.tab_pane().expect("tabs").tabs.iter();
    tabs.filter(|tab| main.is_tab_picked(&tab.id))
        .map(shows)
        .collect()
}

fn widths(runtime: &Runtime<App>) -> Vec<f64> {
    let mut lefts: Vec<(f64, f64)> = { frames(runtime).into_iter() }
        .map(|pane| (pane.frame.left, pane.frame.right - pane.frame.left))
        .collect();
    lefts.dedup_by(|one, other| one.0 == other.0);
    lefts.into_iter().map(|(_, wide)| wide).collect()
}

fn write(runtime: &mut Runtime<App>, words: &str) {
    runtime.key(KeyEvent::from(Key::Text(words.to_owned())));
    settle(runtime);
}

fn written(runtime: &Runtime<App>, thread: &str) -> String {
    let main = main_of(runtime);
    let pane = main.pane_of(thread).and_then(|pane| main.pane_ref(pane));
    pane.expect("a pane").draft.text.to_string()
}

#[test]
fn a_tab_is_dragged_to_another_place_in_its_row() {
    let mut runtime = scene("tabs");
    assert_eq!(order(&runtime), "t1* t4 t3!");
    let from = on_tab(&runtime, "t1");
    let to = within(tab(&runtime, "t3").2, 0.9, 0.5);
    hold(&mut runtime, from, to);
    assert_eq!(pill(&runtime).as_deref(), Some("Move here"));
    let hangs = said(&runtime, "carried").expect("the tab at the pointer");
    assert_eq!(hangs, "Dragging Fog signal starts too late");
    // Nothing has happened yet.
    assert_eq!(order(&runtime), "t1* t4 t3!");
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert_eq!(order(&runtime), "t4 t3 t1*!");
    assert_eq!((pill(&runtime), said(&runtime, "carried")), (None, None));
    // Back between the two others.
    let (from, to) = (
        on_tab(&runtime, "t1"),
        within(tab(&runtime, "t3").2, 0.2, 0.5),
    );
    drag(&mut runtime, from, to);
    assert_eq!(order(&runtime), "t4 t1* t3!");
}

#[test]
fn a_press_that_hardly_moves_only_shows_the_tab() {
    let mut runtime = scene("tabs");
    let [x, y] = on_tab(&runtime, "t4");
    drag(&mut runtime, [x, y], [x + 5.0, y + 3.0]);
    assert_eq!(order(&runtime), "t1 t4* t3!");
    // And one that moves does not show it.
    let [x, y] = on_tab(&runtime, "t1");
    drag(&mut runtime, [x, y], [x + 9.0, y]);
    assert_eq!(order(&runtime), "t1 t4* t3!");
}

#[test]
fn a_tab_dropped_on_a_side_of_a_pane_splits_it() {
    let mut runtime = scene("tabs");
    let body = frames(&runtime)[0].frame;
    // Between the message field, which takes a thread itself, and the window's edge.
    let under = 1.0 - 14.0 / (body.bottom - body.top);
    for (to, says, there) in [
        ([0.9, 0.5], "Side by side", "t1* t3 | t4*!"),
        ([0.1, 0.5], "Side by side", "t4*! | t1* t3"),
        ([0.5, under], "Below", "t1* t3 / t4*!"),
        ([0.5, 0.15], "Above", "t4*! / t1* t3"),
    ] {
        let mut runtime = scene("tabs");
        let from = on_tab(&runtime, "t4");
        let to = within(body, to[0], to[1]);
        hold(&mut runtime, from, to);
        assert_eq!(pill(&runtime).as_deref(), Some(says), "{there}");
        runtime.pointer_up(to[0], to[1]);
        settle(&mut runtime);
        assert_eq!(order(&runtime), there);
        assert_eq!(main_of(&runtime).thread_id(), Some("t4"));
        // The message field of the moved thread has the keyboard.
        write(&mut runtime, "here");
        assert_eq!(written(&runtime, "t4"), "here");
    }
    // At the very edge it gets a column beside all others.
    let from = on_tab(&runtime, "t4");
    let to = [body.right as f32 - 4.0, 400.0];
    hold(&mut runtime, from, to);
    assert_eq!(pill(&runtime).as_deref(), Some("New column"));
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert_eq!(order(&runtime), "t1* t3 | t4*!");
}

#[test]
fn a_tab_goes_to_another_panes_row_with_what_was_written_in_it() {
    let mut runtime = scene("beside-two");
    let before = order(&runtime);
    runtime.update(|app, _| app.main_mut().unwrap().open_in_tab("t5"));
    settle(&mut runtime);
    let place = format!("{}/", main_of(&runtime).keyboard_key());
    let elements = runtime.elements();
    let mut fields = elements.iter().filter(|one| one.path.ends_with("/message"));
    let field = fields.find(|one| one.path.contains(&place));
    let [x, y, w, h] = field.expect("the message field").rect;
    click(&mut runtime, [x + w / 2.0, y + h / 2.0], Mods::default());
    write(&mut runtime, "half a word");
    assert_eq!(written(&runtime, "t5"), "half a word");
    let split = order(&runtime);
    assert_ne!(split, before);
    let from = on_tab(&runtime, "t5");
    let to = within(tab(&runtime, "t3").2, 0.1, 0.5);
    hold(&mut runtime, from, to);
    assert_eq!(pill(&runtime).as_deref(), Some("Add as tab"));
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    let after = order(&runtime);
    assert!(after.contains("t5* t3!"), "{after}");
    assert_eq!(written(&runtime, "t5"), "half a word");
    // The only tab of a pane takes the pane along.
    let from = on_tab(&runtime, "t4");
    let to = within(tab(&runtime, "t1").2, 0.9, 0.5);
    drag(&mut runtime, from, to);
    let after = order(&runtime);
    assert!(
        after.ends_with("t5* t3") && after.contains("t4*!"),
        "{after}"
    );
    assert_eq!(main_of(&runtime).panes().len(), 2);
}

#[test]
fn a_drag_that_is_given_up_changes_nothing() {
    let mut runtime = scene("beside-two");
    let before = order(&runtime);
    let asked = actions(&runtime).len();
    let from = on_tab(&runtime, "t3");
    let there = within(tab(&runtime, "t1").0.frame, 0.1, 0.5);
    // Escape, and the button is still held for a while.
    hold(&mut runtime, from, there);
    assert!(pill(&runtime).is_some());
    escape(&mut runtime);
    assert_eq!((pill(&runtime), said(&runtime, "carried")), (None, None));
    runtime.pointer_move(there[0] + 30.0, there[1]);
    settle(&mut runtime);
    assert!(main_of(&runtime).carried().is_none());
    runtime.pointer_up(there[0] + 30.0, there[1]);
    settle(&mut runtime);
    // Let go where nothing takes it: over the list of threads, and at its own place.
    drag(&mut runtime, from, [100.0, 400.0]);
    let own = within(tab(&runtime, "t3").0.frame, 0.5, 0.5);
    drag(&mut runtime, from, own);
    // Another window came in front.
    hold(&mut runtime, from, there);
    runtime.physical_input(PhysicalInput::FocusLost);
    runtime.cancel_pointer();
    settle(&mut runtime);
    assert!(main_of(&runtime).carried().is_none());
    let focus = |order: &str| order.replace('!', "");
    assert_eq!(focus(&order(&runtime)), focus(&before));
    let news = &actions(&runtime)[asked..];
    let opens = |action: &&talia_native_client::Action| {
        matches!(action, talia_native_client::Action::Call { .. })
    };
    assert_eq!(news.iter().filter(opens).count(), 0);
}

#[test]
fn a_thread_that_goes_away_while_its_tab_is_dragged_is_not_dropped() {
    let mut runtime = scene("beside-two");
    let from = on_tab(&runtime, "t4");
    let to = within(tab(&runtime, "t1").0.frame, 0.1, 0.5);
    hold(&mut runtime, from, to);
    assert!(pill(&runtime).is_some());
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        let mut view = main.view.clone();
        let mut shell = (*view.shell).clone();
        shell.threads.retain(|row| row.id != "t4");
        view.shell = shell.into();
        main.show_at_once(view);
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).carried().is_none());
    let left = order(&runtime);
    assert!(!left.contains("t4"), "{left}");
    runtime.pointer_move(to[0] + 5.0, to[1]);
    settle(&mut runtime);
    runtime.pointer_up(to[0] + 5.0, to[1]);
    settle(&mut runtime);
    assert_eq!(order(&runtime), left);
    assert_eq!(pill(&runtime), None);
}

#[test]
fn several_tabs_are_chosen_moved_and_closed_together() {
    let mut runtime = scene("tabs");
    let [one, four, three] = ["t1", "t4", "t3"].map(|thread| on_tab(&runtime, thread));
    click(&mut runtime, three, command());
    assert_eq!(picked(&runtime), ["t1", "t3"]);
    assert_eq!(order(&runtime), "t1* t4 t3!");
    click(&mut runtime, four, shift());
    assert_eq!(picked(&runtime), ["t1", "t4", "t3"]);
    click(&mut runtime, four, command());
    assert_eq!(picked(&runtime), ["t1", "t3"]);
    // A click lets them go, also one on the shown tab; and so does Escape.
    click(&mut runtime, one, Mods::default());
    assert_eq!(picked(&runtime), Vec::<String>::new());
    click(&mut runtime, four, command());
    key(&mut runtime, Key::Escape, Mods::default());
    assert_eq!(picked(&runtime), Vec::<String>::new());

    // Two go to a pane of their own, in their order.
    click(&mut runtime, three, command());
    let to = within(frames(&runtime)[0].frame, 0.9, 0.5);
    hold(&mut runtime, three, to);
    assert_eq!(picked(&runtime), ["t1", "t3"]);
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    let split = order(&runtime);
    assert!(split.starts_with("t4* | t1"), "{split}");
    assert_eq!(main_of(&runtime).panes().len(), 2);

    // The menu of one of them closes all.
    let other = if split.contains("t1*") { "t3" } else { "t1" };
    let at = on_tab(&runtime, other);
    click(&mut runtime, at, command());
    runtime.secondary_down(at[0], at[1]);
    runtime.secondary_up(at[0], at[1]);
    settle(&mut runtime);
    choose(&mut runtime, "Close selected tabs");
    assert_eq!(order(&runtime), "t4*!");
    // Each can be opened again.
    let again = Mods {
        shift: true,
        ..command()
    };
    key(&mut runtime, Key::Command('t'), again);
    key(&mut runtime, Key::Command('t'), again);
    assert_eq!(order(&runtime).split(' ').count(), 3);
}

#[test]
fn a_tab_that_is_not_chosen_is_dragged_alone() {
    let mut runtime = scene("tabs");
    let [four, three] = ["t4", "t3"].map(|thread| on_tab(&runtime, thread));
    click(&mut runtime, four, command());
    assert_eq!(picked(&runtime), ["t1", "t4"]);
    let to = within(frames(&runtime)[0].frame, 0.9, 0.5);
    hold(&mut runtime, three, to);
    assert_eq!(picked(&runtime), Vec::<String>::new());
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert_eq!(order(&runtime), "t1* t4 | t3*!");
}

#[test]
fn a_thread_of_the_list_is_dragged_beside_the_open_one() {
    let mut runtime = scene("tools");
    let from = on(&runtime, "t3/card");
    let body = frames(&runtime)[0].frame;
    // Still over the list: no pane is offered, and nothing opened.
    let below = [from[0], from[1] + 60.0];
    hold(&mut runtime, from, below);
    assert!(main_of(&runtime).carried().is_none());
    escape(&mut runtime);
    runtime.pointer_up(below[0], below[1]);
    settle(&mut runtime);
    assert_eq!(order(&runtime), "t1*!");
    let to = within(body, 0.9, 0.5);
    hold(&mut runtime, from, to);
    assert_eq!(pill(&runtime).as_deref(), Some("Side by side"));
    escape(&mut runtime);
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert_eq!(order(&runtime), "t1*!");
    drag(&mut runtime, from, to);
    assert_eq!(order(&runtime), "t1* | t3*!");
    // One that has a tab is moved, not opened twice.
    let to = within(tab(&runtime, "t1").2, 0.9, 0.5);
    drag(&mut runtime, from, to);
    assert_eq!(order(&runtime), "t1 t3*!");
}

#[test]
fn a_thread_let_go_over_a_message_field_is_added_to_the_message() {
    let mut runtime = scene("beside-two");
    let before = order(&runtime);
    let panes = main_of(&runtime).panes();
    let [here, there] = [panes[0], panes[1]];
    let field = |runtime: &Runtime<App>, pane| {
        let place = main_of(runtime).pane_ref(pane).expect("a pane").place();
        on_in(runtime, &format!("pane:{place}/"), "/composer")
    };
    let open = [here, there].map(|pane| {
        let main = main_of(&runtime);
        let open = main.with_pane(pane, |main| main.thread_id().map(str::to_owned));
        open.flatten().expect("a thread")
    });
    let from = on(&runtime, "t5/card");
    // Over the list a row is not a file: nothing is said about folders.
    hold(&mut runtime, from, [from[0], from[1] - 40.0]);
    assert!(runtime.find("folder-drop").is_none());
    escape(&mut runtime);
    runtime.pointer_up(from[0], from[1] - 40.0);
    settle(&mut runtime);
    for (pane, open) in [here, there].into_iter().zip(&open) {
        let to = field(&runtime, pane);
        hold(&mut runtime, from, to);
        // The field takes it: no place in the panes is offered.
        assert_eq!(pill(&runtime), None);
        assert!(runtime.find("takes").is_some());
        let words = said(&runtime, "mention-pill");
        assert_eq!(words.as_deref(), Some("Mention thread"));
        runtime.pointer_up(to[0], to[1]);
        settle(&mut runtime);
        assert!(runtime.find("takes").is_none());
        assert!(main_of(&runtime).carried().is_none());
        assert_eq!(order(&runtime), before);
        let words = written(&runtime, open);
        // The chip shows the thread's title.
        assert!(words.contains("weather client"), "{words}");
    }
    // Past the field it is a pane's again.
    let to = within(frames(&runtime)[0].frame, 0.5, 0.3);
    let over = field(&runtime, here);
    hold(&mut runtime, from, over);
    runtime.pointer_move(to[0], to[1]);
    settle(&mut runtime);
    assert!(pill(&runtime).is_some());
    assert!(runtime.find("takes").is_none());
    escape(&mut runtime);
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert_eq!(order(&runtime), before);
}

#[test]
fn a_tab_let_go_over_another_message_field_is_added_to_that_message() {
    let mut runtime = scene("beside-two");
    let before = order(&runtime);
    let field = |runtime: &Runtime<App>, thread: &str| {
        let main = main_of(runtime);
        let pane = main.pane_of(thread).expect("a pane");
        let place = main.pane_ref(pane).expect("a pane").place();
        on_in(runtime, &format!("pane:{place}/"), "/composer")
    };
    let from = on_tab(&runtime, "t3");
    // Not into its own.
    let own = field(&runtime, "t3");
    hold(&mut runtime, from, own);
    assert!(runtime.find("takes").is_none());
    let to = field(&runtime, "t1");
    runtime.pointer_move(to[0], to[1]);
    settle(&mut runtime);
    assert_eq!(pill(&runtime), None);
    assert!(runtime.find("takes").is_some());
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert!(runtime.find("takes").is_none());
    // Only the keyboard went to the pane that was pressed.
    let after = order(&runtime).replace('!', "");
    assert_eq!(after, before.replace('!', ""));
    assert_eq!(written(&runtime, "t3"), "");
    let words = written(&runtime, "t1");
    let title = &main_of(&runtime)
        .view
        .shell
        .thread("t3")
        .expect("a row")
        .title;
    assert!(
        words.contains(title.trim_end_matches('?')),
        "{words} has no {title}"
    );
}

#[test]
fn the_tab_of_a_file_goes_to_the_side_of_a_conversation_and_back() {
    let mut runtime = scene("tools");
    let open = |app: &mut App, path: &str| {
        let main = app.main_mut().expect("main");
        main.open_surface(Surface::File(path.to_owned()));
    };
    for path in ["a.rs", "b.rs"] {
        runtime.update(|app, _| open(app, path));
        settle(&mut runtime);
    }
    let [a, b] = ["file:a.rs", "file:b.rs"];
    let before = order(&runtime);
    assert!(
        before.contains(" | ") && before.ends_with("file:b.rs*!"),
        "{before}"
    );
    let thread = main_of(&runtime).thread_id().expect("a thread").to_owned();
    // Below the conversation, whose field does not take a file.
    let from = on_tab(&runtime, a);
    let to = within(tab(&runtime, &thread).0.frame, 0.5, 0.97);
    hold(&mut runtime, from, to);
    assert_eq!(pill(&runtime).as_deref(), Some("Below"));
    assert!(runtime.find("takes").is_none());
    assert_eq!(said(&runtime, "carried").as_deref(), Some("Dragging a.rs"));
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    let split = order(&runtime);
    assert!(split.contains(" / file:a.rs*! | "), "{split}");
    let shows = |runtime: &Runtime<App>, path: &str| {
        let held = main_of(runtime).held().expect("a file");
        held.thread == thread && held.surface == Surface::File(path.to_owned())
    };
    assert!(shows(&runtime, "a.rs"));
    // And back before the other file.
    let from = on_tab(&runtime, a);
    let to = within(tab(&runtime, b).2, 0.1, 0.5);
    hold(&mut runtime, from, to);
    assert_eq!(pill(&runtime).as_deref(), Some("Add as tab"));
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert!(shows(&runtime, "a.rs"));
    let after = order(&runtime);
    assert!(after.ends_with(" | file:a.rs* file:b.rs!"), "{after}");
    // Both at once, with the conversation left as it was.
    for id in [a, b] {
        let at = on_tab(&runtime, id);
        click(&mut runtime, at, command());
    }
    let from = on_tab(&runtime, b);
    let to = within(tab(&runtime, &thread).2, 0.1, 0.5);
    drag(&mut runtime, from, to);
    let after = order(&runtime);
    assert!(
        after.starts_with("file:a.rs* file:b.rs") && !after.contains('|'),
        "{after}"
    );
}

#[test]
fn a_threads_menu_opens_it_to_the_side() {
    let mut runtime = scene("tools");
    let menu = |runtime: &mut Runtime<App>, thread: &str| {
        let [x, y] = on(runtime, &format!("{thread}/card"));
        runtime.secondary_down(x, y);
        runtime.secondary_up(x, y);
        settle(runtime);
        let elements = runtime.elements();
        let entries = elements.iter().filter(|one| one.role == "menuitem");
        entries
            .filter_map(|one| one.accessible_name.clone())
            .next()
            .expect("an entry")
    };
    // Not for the one that is open.
    assert_ne!(menu(&mut runtime, "t1"), "Open to the side");
    escape(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(menu(&mut runtime, "t3"), "Open to the side");
    choose(&mut runtime, "Open to the side");
    assert_eq!(order(&runtime), "t1* | t3*!");
    assert!(main_of(&runtime).row_menu().is_none(), "the menu goes");
    write(&mut runtime, "here");
    assert_eq!(written(&runtime, "t3"), "here");
}

/// What was asked of the server about where threads stand in the list, each with its thread.
fn arranged(runtime: &Runtime<App>) -> Vec<(String, String)> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } => Some(&call.payload),
        _ => None,
    });
    let text = |payload: &Value, key: &str| payload[key].as_str().unwrap_or_default().to_owned();
    calls
        .map(|payload| (text(payload, "type"), text(payload, "threadId")))
        .filter(|(kind, _)| kind.contains("reorder"))
        .collect()
}

#[test]
fn without_the_working_section_what_runs_is_arranged_too() {
    let mut runtime = scene("settings-general");
    crate::appearance::click(&mut runtime, "set-working-shelf");
    runtime.update(|app, _| app.main_mut().unwrap().close_settings());
    settle(&mut runtime);
    let running = |runtime: &Runtime<App>| {
        let rows = &main_of(runtime).view.shell.threads;
        let row = rows.iter().find(|row| row.section == Section::Working);
        row.expect("one that runs").id.clone()
    };
    let running = running(&runtime);
    let card = format!("{running}/card");
    let list = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let mut cards: Vec<(f32, String)> = { elements.iter() }
            .filter(|one| one.path.ends_with("/card") && one.path.contains("/threads/"))
            .map(|one| (one.rect[1], one.path.clone()))
            .collect();
        cards.sort_by(|a, b| a.0.total_cmp(&b.0));
        let names = cards.into_iter().map(|(_, path)| {
            let mut parts = path.rsplit('/');
            parts.nth(1).expect("a thread").to_owned()
        });
        names.collect::<Vec<_>>()
    };
    let before = list(&runtime);
    let at = before.iter().position(|id| *id == running);
    let at = at.expect("it stands in the list");
    let other = if at == 0 { 1 } else { at - 1 };
    let from = on(&runtime, &card);
    let [x, y] = on(&runtime, &format!("{}/card", before[other]));
    let to = [x, if other > at { y + 30.0 } else { y - 30.0 }];
    hold(&mut runtime, from, to);
    assert!(runtime.find("drop-line").is_some());
    assert_eq!(pill(&runtime), None);
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    // It stands there at once, before the server has answered.
    let mut after = before;
    after.swap(at, other);
    assert_eq!(list(&runtime), after);
    let told = ("thread.active.reorder".to_owned(), running);
    assert_eq!(arranged(&runtime), [told]);
    // And into a pane, which tells the server nothing.
    let from = on(&runtime, &card);
    let to = within(frames(&runtime)[0].frame, 0.9, 0.5);
    hold(&mut runtime, from, to);
    assert!(pill(&runtime).is_some());
    assert!(runtime.find("drop-line").is_none());
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).panes().len(), 2);
    assert_eq!(arranged(&runtime).len(), 1);
}

#[test]
fn a_new_tab_is_dragged_from_the_plus() {
    let mut runtime = scene("tools");
    let from = on(&runtime, "tab-strip/new-tab");
    let to = within(frames(&runtime)[0].frame, 0.5, 0.9);
    drag(&mut runtime, from, to);
    assert_eq!(order(&runtime), "t1* / new*!");
    // What is dropped into it takes its place.
    let from = on(&runtime, "t4/card");
    let to = within(tab(&runtime, "new").2, 0.9, 0.5);
    drag(&mut runtime, from, to);
    let after = order(&runtime);
    assert!(after.contains("t4*!"), "{after}");
}

#[test]
fn a_narrow_window_shows_only_the_pane_with_the_keyboard() {
    let mut runtime = scene_in("beside-two", (640.0, 480.0), now);
    let shown_first = order(&runtime);
    let count = main_of(&runtime).panes().len();
    assert!(count > 1);
    let shown = |runtime: &Runtime<App>| {
        let elements = runtime.elements();
        let fields = elements
            .iter()
            .filter(|one| one.path.ends_with("/composer"));
        (fields.count(), frames(runtime).len())
    };
    assert_eq!(shown(&runtime), (1, 1));
    // It has all the room that the panes have.
    let ([alone], all) = (&*frames(&runtime), main_of(&runtime).panes_frame()) else {
        panic!("one pane");
    };
    assert_eq!(Some(alone.frame), all);
    assert!(alone.frame.right > 600.0, "{:?}", alone.frame);
    let first = frames(&runtime)[0].pane.clone();
    // The other one is gone to, not opened again.
    let other = if shown_first.contains("t1*!") {
        "t3"
    } else {
        "t1"
    };
    runtime.update(|app, _| app.main_mut().unwrap().open_thread(other));
    settle(&mut runtime);
    assert_eq!(shown(&runtime), (1, 1));
    assert_ne!(frames(&runtime)[0].pane, first);
    assert_eq!(main_of(&runtime).panes().len(), count);
}

#[test]
fn the_edge_between_two_columns_is_dragged() {
    let mut runtime = scene("beside-two");
    let wide = widths(&runtime);
    assert!((wide[0] - wide[1]).abs() < 1.0, "{wide:?}");
    let left = tab(&runtime, "t1").0.frame;
    let from = [left.right as f32 + 4.0, 300.0];
    hold(&mut runtime, from, [from[0] + 100.0, 320.0]);
    assert!(said(&runtime, "edge-pill").is_some_and(|words| words.ends_with("% width")));
    let held = widths(&runtime);
    assert!((held[0] - wide[0] - 100.0).abs() < 1.0, "{held:?}");
    // Given up: as it was.
    escape(&mut runtime);
    runtime.pointer_up(from[0] + 100.0, 320.0);
    settle(&mut runtime);
    assert_eq!(widths(&runtime), wide);
    drag(&mut runtime, from, [from[0] + 100.0, 320.0]);
    assert_eq!(widths(&runtime), held);
    assert_eq!(said(&runtime, "edge-pill"), None);
    // Never narrower than can be read.
    let from = [from[0] + 100.0, 300.0];
    drag(&mut runtime, from, [270.0, 300.0]);
    let least = widths(&runtime)[0];
    assert!((least - 416.0).abs() < 1.5, "{least}");
}

#[test]
fn the_edge_between_two_panes_of_a_column_is_dragged() {
    let mut runtime = scene("beside-two");
    let high = |runtime: &Runtime<App>| {
        ["t3", "t4"].map(|thread| {
            let frame = tab(runtime, thread).0.frame;
            frame.bottom - frame.top
        })
    };
    let before = high(&runtime);
    let upper = tab(&runtime, "t3").0.frame;
    let from = [(upper.left + upper.right) as f32 / 2.0, upper.bottom as f32];
    drag(&mut runtime, from, [from[0], from[1] - 80.0]);
    let after = high(&runtime);
    assert!((before[0] - after[0] - 80.0).abs() < 1.0, "{after:?}");
    assert!((after[1] - before[1] - 80.0).abs() < 1.0, "{after:?}");
    // Never lower than a pane is of use.
    drag(
        &mut runtime,
        [from[0], from[1] - 80.0],
        [from[0], upper.top as f32 + 20.0],
    );
    let least = high(&runtime)[0];
    assert!((least - 240.0).abs() < 2.5, "{least}");
}

#[test]
fn an_edge_with_the_keyboard_goes_from_fraction_to_fraction() {
    let mut runtime = scene("beside-two");
    let elements = runtime.elements();
    let edge =
        { elements.iter() }.find(|one| one.accessible_name.as_deref() == Some("Resize column"));
    let path = edge.expect("an edge").path.clone();
    let parent = path.rsplit('/').nth(1).expect("a parent").to_owned();
    runtime.update(move |_, tx| tx.focus_when_shown_in(parent, "face", true));
    settle(&mut runtime);
    key(&mut runtime, Key::Right, Mods::default());
    assert_eq!(
        said(&runtime, "edge-pill").as_deref(),
        Some("⅔ width"),
        "{:?}",
        widths(&runtime)
    );
    key(&mut runtime, Key::Left, Mods::default());
    assert_eq!(said(&runtime, "edge-pill").as_deref(), Some("½ width"));
    // The words go when the keyboard does.
    runtime.click("message");
    settle(&mut runtime);
    assert_eq!(said(&runtime, "edge-pill"), None);
}

#[test]
fn the_keys_move_a_pane_pull_it_and_set_its_width() {
    let mut runtime = scene("beside-two");
    assert_eq!(order(&runtime), "t1*! | t3* / t4*");
    let moves = if cfg!(target_os = "macos") {
        Mods {
            alt: true,
            ctrl: true,
            ..command()
        }
    } else {
        Mods {
            alt: true,
            shift: true,
            ..command()
        }
    };
    let alt = Mods {
        alt: true,
        ..command()
    };
    for (pressed, mods, there) in [
        (Key::Right, moves, "t3* / t4* | t1*!"),
        (Key::Left, moves, "t1*! | t3* / t4*"),
        (Key::Command(']'), alt, "t3* / t4* / t1*!"),
        (Key::Up, moves, "t3* / t1*! / t4*"),
        (Key::Command('['), alt, "t1*! | t3* / t4*"),
        (Key::End, alt, "t1* | t3*! / t4*"),
        (Key::Down, moves, "t1* | t4* / t3*!"),
        (Key::Command(']'), alt, "t1* | t4* | t3*!"),
        (Key::Home, alt, "t1*! | t4* | t3*"),
    ] {
        key(&mut runtime, pressed.clone(), mods);
        assert_eq!(order(&runtime), there, "{pressed:?}");
    }
    let before = widths(&runtime)[0];
    key(&mut runtime, Key::Command('r'), alt);
    let after = widths(&runtime)[0];
    assert!(after > before + 20.0, "{before} {after}");
    write(&mut runtime, "still here");
    assert_eq!(written(&runtime, "t1"), "still here");
}

#[test]
fn what_was_arranged_is_there_after_a_restart() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        for (id, title) in [("one", "First"), ("two", "Second")] {
            server.create_thread(&session, id, title).await;
        }
        (server, session)
    });
    let store = Store::in_home(&home.path().join("home"));
    store.save(&session).expect("a session");
    let start = || {
        let host = host_with(store.clone(), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        until(&mut runtime, "a thread", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.thread().is_some())
        });
        runtime
    };
    let shown = |runtime: &mut Runtime<App>, count: usize| {
        until(runtime, "the panes", |runtime| {
            let panes = frames(runtime);
            panes.len() == count && panes.iter().all(|pane| !pane.tabs.is_empty())
        });
    };
    let mut runtime = start();
    runtime.update(|app, _| {
        let main = app.main_mut().unwrap();
        main.open_in_tab("one");
        main.open_in_tab("two");
    });
    until(&mut runtime, "two tabs", |runtime| {
        frames(runtime).iter().any(|pane| pane.tabs.len() == 2)
    });
    // Without waiting for rest: a live window always has something to do.
    let slowly = |runtime: &mut Runtime<App>, from: Point, to: Point| {
        runtime.pointer_move(from[0], from[1]);
        runtime.pointer_down(from[0], from[1]);
        runtime.frame(crate::FRAME);
        runtime.pointer_move(to[0], to[1]);
        runtime.frame(crate::FRAME);
        runtime.pointer_up(to[0], to[1]);
        runtime.frame(crate::FRAME);
    };
    let from = on_tab(&runtime, "one");
    let to = within(frames(&runtime)[0].frame, 0.1, 0.5);
    slowly(&mut runtime, from, to);
    shown(&mut runtime, 2);
    assert_eq!(order(&runtime), "one*! | two*");
    until(&mut runtime, "columns as wide as each other", |runtime| {
        widths(runtime).len() == 2
    });
    let edge = tab(&runtime, "one").0.frame.right as f32 + 4.0;
    slowly(&mut runtime, [edge, 300.0], [edge + 60.0, 300.0]);
    let shares = |runtime: &Runtime<App>| -> Vec<f32> {
        let columns = main_of(runtime).pane_columns();
        columns.iter().map(|column| column.width).collect()
    };
    let before = shares(&runtime);
    assert!(before[0] > before[1] + 0.05, "{before:?}");
    drop(runtime);

    let mut runtime = start();
    shown(&mut runtime, 2);
    assert_eq!(order(&runtime), "one*! | two*");
    assert_eq!(shares(&runtime), before);
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn chosen_tabs_with_a_shell_are_closed_only_after_one_question() {
    let command_w = |runtime: &mut Runtime<App>| key(runtime, Key::Command('w'), command());
    let cross = |runtime: &mut Runtime<App>| {
        let id = tab(runtime, "t1").1;
        let elements = runtime.elements();
        let mut paths = elements.iter().map(|one| one.path.to_string());
        let found = paths.find(|path| path.contains(&id) && path.ends_with("/close"));
        runtime.click(&found.expect("a cross"));
        settle(runtime);
    };
    for by_key in [true, false] {
        let mut runtime = scene("tools");
        let main = |runtime: &mut Runtime<App>, act: &dyn Fn(&mut Main)| {
            runtime.update(|app, _| act(app.main_mut().expect("the main screen")));
            settle(runtime);
        };
        main(&mut runtime, &|main| {
            main.open_surface(Surface::File("notes.txt".to_owned()));
        });
        let (number, _) = asked(&runtime, "projects.readFile").expect("a read");
        main(&mut runtime, &|main| {
            let answer = Ok(serde_json::json!({
                "relativePath": "notes.txt", "contents": "one\n", "byteLength": 4, "truncated": false,
            }));
            main.heard(Event::Answered { number, answer });
        });
        main(&mut runtime, &|main| {
            let edit = main.file_editor_mut("notes.txt").expect("the editor");
            edit.text = "mine\n".to_owned();
        });
        main(&mut runtime, &Main::new_terminal);
        main(&mut runtime, &Main::new_terminal);
        // All in the pane of the thread.
        let all = order(&runtime);
        let mut others: Vec<String> = { all.split([' ', '|', '/', '*', '!']) }
            .filter(|one| one.contains(':'))
            .map(str::to_owned)
            .collect();
        others.sort();
        assert_eq!(others.len(), 3, "{others:?}");
        for other in &others {
            if tab(&runtime, other).0.pane != tab(&runtime, "t1").0.pane {
                let (from, to) = (on_tab(&runtime, other), on_tab(&runtime, "t1"));
                drag(&mut runtime, from, to);
            }
        }
        assert_eq!(main_of(&runtime).panes().len(), 1, "{}", order(&runtime));
        let at = on_tab(&runtime, "t1");
        click(&mut runtime, at, Mods::default());
        for other in &others {
            let at = on_tab(&runtime, other);
            click(&mut runtime, at, command());
        }
        assert_eq!(picked(&runtime).len(), 4);

        if by_key {
            command_w(&mut runtime);
        } else {
            cross(&mut runtime);
        }
        // The thread and the file are closed, the shells wait for the answer.
        let left = order(&runtime);
        assert!(!left.contains("t1") && !left.contains("file:"), "{left}");
        assert_eq!(left.matches("terminal:").count(), 2, "{left}");
        let asks = |runtime: &Runtime<App>| {
            let elements = runtime.elements();
            let mut names = elements
                .iter()
                .filter_map(|one| one.accessible_name.clone());
            names.any(|name| name == "Close 2 terminals?")
        };
        assert!(asks(&runtime));
        // What was typed is not lost with its tab: it is written, or waits to be.
        assert!(main_of(&runtime).is_file_unsaved("t1", "notes.txt"));
        runtime.click("close-cancel");
        settle(&mut runtime);
        assert_eq!(order(&runtime).matches("terminal:").count(), 2);

        let at = on_tab(&runtime, &others[1]);
        click(&mut runtime, at, Mods::default());
        let at = on_tab(&runtime, &others[2]);
        click(&mut runtime, at, command());
        main(&mut runtime, &|main| {
            assert!(main.close_picked());
        });
        assert!(asks(&runtime));
        runtime.click("close-confirm");
        settle(&mut runtime);
        assert!(!order(&runtime).contains("terminal:"));
    }
}
