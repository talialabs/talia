//! More tabs than fit into a pane: the row scrolls, and the shown tab and "+" stay in sight.

use rune::{Key, KeyEvent, Mods, Runtime, WheelEvent};
use talia_native::app::App;

use crate::drag::{drag, hold, on, on_tab, order, tab, within};
use crate::panes::main_mut;
use crate::window::main_of;
use crate::{scene, settle};

type Rect = [f32; 4];

/// What the pane with the keyboard draws there.
fn rect(runtime: &Runtime<App>, path: &str) -> Option<Rect> {
    let pane = main_of(runtime).pane_key();
    let elements = runtime.elements();
    let mut found = { elements.iter() }.filter(|one| one.path.contains(&pane));
    found
        .find(|one| one.path.ends_with(path))
        .map(|one| one.rect)
}

fn is_in([x, _, w, _]: Rect, [left, _, wide, _]: Rect) -> bool {
    x >= left - 0.5 && x + w <= left + wide + 0.5
}

/// The shown tab is seen whole and beside no button, and so is "+".
fn in_sight(runtime: &Runtime<App>) {
    let main = main_of(runtime);
    let pane = main.tab_pane().expect("tabs");
    let shown = pane.active.clone().expect("a shown tab");
    let row = rect(runtime, "/tabs").expect("the row");
    let shown = rect(runtime, &format!("thread-tab:{shown}")).expect("the shown tab");
    assert!(is_in(shown, row), "{shown:?} in {row:?}");
    for button in ["tabs-before", "tabs-after"] {
        if let Some([x, _, w, _]) = rect(runtime, button) {
            let clear = shown[0] >= x + w || shown[0] + shown[2] <= x;
            assert!(clear, "{shown:?} beside {button} at {x}");
        }
    }
    let frames = main.pane_frames();
    let pane = frames.iter().find(|one| one.pane == main.place());
    let pane = pane.expect("the pane").frame;
    let around = [pane.left, 0.0, pane.right - pane.left, 0.0].map(|side| side as f32);
    let plus = rect(runtime, "new-tab").expect("a plus");
    assert!(is_in(plus, around), "{plus:?} in {around:?}");
    assert!(is_in(row, around), "{row:?} in {around:?}");
    assert!(plus[0] >= row[0] + row[2]);
}

/// Whether there is a button at the start, and at the end.
fn ends(runtime: &Runtime<App>) -> [bool; 2] {
    ["tabs-before", "tabs-after"].map(|button| rect(runtime, button).is_some())
}

fn start(runtime: &Runtime<App>) -> f32 {
    let main = main_of(runtime);
    let first = main.tab_pane().expect("tabs").tabs[0].id.clone();
    rect(runtime, &format!("thread-tab:{first}")).expect("a tab")[0]
}

fn act(runtime: &mut Runtime<App>, act: impl FnOnce(&mut talia_native::app::Main)) {
    act(main_mut(runtime));
    settle(runtime);
}

fn show(runtime: &mut Runtime<App>, thread: &str) {
    let (_, id, _) = tab(runtime, thread);
    act(runtime, |main| main.show_tab(&id));
}

/// The last tab of the row.
const LAST: &str = "file:src/harbour/lamp_9.rs";

#[test]
fn the_shown_tab_and_the_plus_stay_in_sight() {
    let mut runtime = scene("many-tabs");
    assert_eq!(main_of(&runtime).tab_pane().expect("tabs").tabs.len(), 10);
    in_sight(&runtime);
    assert_eq!(ends(&runtime), [true, false]);
    // Round from the last to the first, and on.
    act(&mut runtime, |main| main.step_tab(false));
    in_sight(&runtime);
    assert_eq!(ends(&runtime), [false, true]);
    for _ in 0..5 {
        let mods = Mods {
            ctrl: true,
            cmd: !cfg!(target_os = "macos"),
            ..Mods::default()
        };
        let key = Key::Tab;
        runtime.key(KeyEvent { key, mods });
        settle(&mut runtime);
        in_sight(&runtime);
    }
    assert_eq!(ends(&runtime), [true, true]);
    act(&mut runtime, |main| main.step_tab(true));
    in_sight(&runtime);
    // Another one is opened, also a page and a new tab, and they are closed again.
    act(&mut runtime, |main| {
        main.open_surface(talia_native::app::right::Surface::Diff)
    });
    in_sight(&runtime);
    act(&mut runtime, |main| {
        main.open_page(talia_native::app::pages::Page::Issues)
    });
    in_sight(&runtime);
    act(&mut runtime, |main| main.new_tab());
    in_sight(&runtime);
    while main_of(&runtime).tab_pane().expect("tabs").tabs.len() > 1 {
        let shown = main_of(&runtime)
            .tab_pane()
            .and_then(|pane| pane.active.clone());
        let shown = shown.expect("a shown tab");
        act(&mut runtime, |main| main.close_tab(&shown));
        in_sight(&runtime);
    }
    assert_eq!(ends(&runtime), [false, false]);
}

#[test]
fn a_pane_that_gets_narrower_keeps_its_shown_tab_in_sight() {
    let mut runtime = scene("many-tabs");
    show(&mut runtime, "file:src/harbour/lamp_6.rs");
    act(&mut runtime, |main| {
        main.open_beside("t4", talia_native_client::tabs::Direction::Right);
    });
    for pane in main_of(&runtime).panes() {
        act(&mut runtime, |main| {
            main.focus_pane(pane);
        });
        in_sight(&runtime);
    }
}

#[test]
fn the_buttons_at_the_ends_go_along_the_row() {
    let mut runtime = scene("many-tabs");
    let pane = main_of(&runtime).pane_key();
    let press = |runtime: &mut Runtime<App>, key: &str| {
        let [x, y, w, h] = rect(runtime, key).unwrap_or_else(|| panic!("no {key} in {pane}"));
        runtime.pointer_move(x + w / 2.0, y + h / 2.0);
        runtime.pointer_down(x + w / 2.0, y + h / 2.0);
        runtime.pointer_up(x + w / 2.0, y + h / 2.0);
        settle(runtime);
    };
    let before = order(&runtime);
    let mut presses = 0;
    while ends(&runtime)[0] {
        let was = start(&runtime);
        press(&mut runtime, "tabs-before");
        assert!(start(&runtime) > was);
        presses += 1;
    }
    assert!((2..10).contains(&presses), "{presses}");
    assert_eq!(ends(&runtime), [false, true]);
    while ends(&runtime)[1] {
        let was = start(&runtime);
        press(&mut runtime, "tabs-after");
        assert!(start(&runtime) < was);
    }
    // Only the view of them has changed.
    assert_eq!(order(&runtime), before);
    in_sight(&runtime);
}

#[test]
fn a_wheel_over_the_row_and_beside_it_goes_along_it() {
    let mut runtime = scene("many-tabs");
    let first = main_of(&runtime).tab_pane().expect("tabs").tabs[0]
        .id
        .clone();
    act(&mut runtime, |main| main.show_tab(&first));
    let row = rect(&runtime, "/tabs").expect("the row");
    let plus = rect(&runtime, "new-tab").expect("a plus");
    let still = start(&runtime);
    let over = [row[0] + 60.0, row[1] + 18.0];
    let button = on(&runtime, "/tabs-after");
    // A wheel that turns down, a trackpad that goes left, and one that goes up.
    for (at, by, notch) in [
        (over, [0.0, -60.0], true),
        (over, [-60.0, 0.0], false),
        (over, [0.0, -60.0], false),
        (button, [0.0, -60.0], true),
        ([plus[0] + 12.0, plus[1] + 12.0], [0.0, -60.0], false),
    ] {
        let was = start(&runtime);
        let turn = |by: [f32; 2]| {
            let mut event = WheelEvent::default();
            (event.x, event.y) = (at[0], at[1]);
            (event.dx, event.dy) = (by[0], by[1]);
            (event.precise, event.notch) = (!notch, notch);
            event
        };
        runtime.wheel_event(turn(by));
        settle(&mut runtime);
        assert!(
            start(&runtime) < was - 30.0,
            "{by:?} at {at:?}: {} {was}",
            start(&runtime)
        );
        // It stays there: the shown tab is not fetched back.
        settle(&mut runtime);
        assert!(start(&runtime) < was - 30.0);
        runtime.wheel_event(turn(by.map(|by| -2.0 * by)));
        settle(&mut runtime);
    }
    assert!((start(&runtime) - still).abs() < 1.0);
    // Held keys make it something else.
    let mut event = WheelEvent::default();
    (event.x, event.y, event.dy) = (over[0], over[1], -60.0);
    event.mods = Mods {
        alt: true,
        ..Mods::default()
    };
    runtime.wheel_event(event);
    settle(&mut runtime);
    assert!((start(&runtime) - still).abs() < 1.0);
}

#[test]
fn a_tab_is_dragged_to_its_place_in_a_scrolled_row() {
    let mut runtime = scene("many-tabs");
    assert_eq!(ends(&runtime), [true, false]);
    let from = on_tab(&runtime, LAST);
    let to = within(tab(&runtime, "file:src/harbour/lamp_8.rs").2, 0.2, 0.5);
    drag(&mut runtime, from, to);
    let after = order(&runtime);
    let end = "lamp_7.rs file:src/harbour/lamp_9.rs* file:src/harbour/lamp_8.rs!";
    assert!(after.ends_with(end), "{after}");
    in_sight(&runtime);
    // Held at the start, the row comes along, and the tab goes where it is then.
    let from = on_tab(&runtime, LAST);
    let row = rect(&runtime, "/tabs").expect("the row");
    let to = [row[0] + 60.0, row[1] + 18.0];
    let at_start = [row[0] + 4.0, row[1] + 18.0];
    hold(&mut runtime, from, to);
    runtime.pointer_move(at_start[0], at_start[1]);
    for _ in 0..600 {
        runtime.frame(crate::FRAME);
    }
    let far = start(&runtime);
    assert!(far >= row[0] - 1.0, "{far} {row:?}");
    let to = within(tab(&runtime, "file:src/harbour/lamp_1.rs").2, 0.2, 0.5);
    runtime.pointer_move(to[0], to[1]);
    settle(&mut runtime);
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    let after = order(&runtime);
    let start = "| t3 file:src/harbour/lamp_9.rs* file:src/harbour/lamp_1.rs ";
    assert!(after.contains(start), "{after}");
    in_sight(&runtime);
}

#[test]
fn a_press_at_the_end_of_the_row_does_not_move_it() {
    let mut runtime = scene("many-tabs");
    let [x, y] = on(&runtime, "/tabs-before");
    let was = start(&runtime);
    // On the tab beside the button.
    runtime.pointer_move(x + 20.0, y);
    runtime.pointer_down(x + 20.0, y);
    for _ in 0..30 {
        runtime.frame(crate::FRAME);
    }
    assert!((start(&runtime) - was).abs() < 0.5);
    runtime.pointer_up(x + 20.0, y);
    settle(&mut runtime);
    in_sight(&runtime);
}
