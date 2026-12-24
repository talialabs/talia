//! The lists under the message field float over their buttons: nothing in the layout makes room for
//! one, a press beside it closes it, and another button's press opens that button's list.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;

use crate::window::actions;
use crate::{FRAME, scene, settle};

fn rect(runtime: &Runtime<App>, key: &str) -> [f32; 4] {
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.key.as_deref() == Some(key) && !one.exiting);
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

/// The name of the open list, if one is open.
fn open(runtime: &Runtime<App>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    let menu = all.find(|one| one.key.as_deref() == Some("menu") && !one.exiting);
    menu.and_then(|menu| menu.label)
}

fn press_at(runtime: &mut Runtime<App>, x: f32, y: f32) {
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    for _ in 0..3 {
        runtime.frame(FRAME);
    }
    settle(runtime);
}

/// A press where the button stands, on whatever lies on top there.
fn press(runtime: &mut Runtime<App>, key: &str) {
    let [x, y, wide, high] = rect(runtime, key);
    press_at(runtime, x + wide / 2.0, y + high / 2.0);
}

fn closed() -> Runtime<App> {
    let mut runtime = scene("model-favourites");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_eq!(open(&runtime), None);
    runtime
}

#[test]
fn a_list_of_the_field_floats_over_its_button_and_pushes_nothing() {
    let mut runtime = closed();
    let composer = rect(&runtime, "composer");
    for (button, name) in [("model", "Model"), ("access", "Access")] {
        press(&mut runtime, button);
        assert_eq!(open(&runtime).as_deref(), Some(name));
        assert_eq!(
            rect(&runtime, "composer"),
            composer,
            "{name} pushes the field"
        );
        let [_, over, _, high] = rect(&runtime, "menu");
        let [_, under, ..] = rect(&runtime, button);
        assert!(
            over + high <= under,
            "{name} does not stand over its button"
        );
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert_eq!(open(&runtime), None);
    }
}

#[test]
fn another_button_opens_its_own_list_and_a_press_beside_closes_it() {
    let mut runtime = closed();
    let composer = rect(&runtime, "composer");
    press(&mut runtime, "model");
    press(&mut runtime, "access");
    assert_eq!(open(&runtime).as_deref(), Some("Access"));
    // An empty place of the list is the list's.
    let [x, y, ..] = rect(&runtime, "menu");
    press_at(&mut runtime, x + 3.0, y + 3.0);
    assert_eq!(open(&runtime).as_deref(), Some("Access"));
    let sent = actions(&runtime).len();
    press_at(&mut runtime, 700.0, 60.0);
    assert_eq!(open(&runtime), None);
    assert_eq!(actions(&runtime).len(), sent);
    // So does one outside the pane, in the list of threads, which it does nothing to.
    press(&mut runtime, "model");
    let [.., wide, _] = rect(&runtime, "menu");
    assert_eq!(wide, 360.0, "the pane narrows the list");
    press(&mut runtime, "new-thread");
    assert_eq!(open(&runtime), None);
    assert_eq!(actions(&runtime).len(), sent);
    assert_eq!(rect(&runtime, "composer"), composer);
    // The same button shuts what it opened.
    press(&mut runtime, "access");
    press(&mut runtime, "access");
    assert_eq!(open(&runtime), None);
}

fn has_keyboard(runtime: &Runtime<App>) -> String {
    let mut all = runtime.elements().into_iter();
    let focused = all.find(|one| one.focused);
    focused.map(|one| one.path).unwrap_or_default()
}

/// Beside another pane, the search and the lines of a floated list get the keyboard, by the
/// pointer too: it is still looked up by its pane, though it is drawn outside its box.
#[test]
fn beside_another_pane_a_list_still_takes_the_keyboard() {
    let mut runtime = scene("beside-two");
    press(&mut runtime, "access");
    assert_eq!(open(&runtime).as_deref(), Some("Access"));
    let [x, y, wide, high] = rect(&runtime, "access:auto");
    runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
    settle(&mut runtime);
    let at = has_keyboard(&runtime);
    assert!(at.ends_with("access:auto"), "the keyboard is at {at:?}");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(open(&runtime), None);

    press(&mut runtime, "model");
    assert_eq!(open(&runtime).as_deref(), Some("Model"));
    let at = has_keyboard(&runtime);
    assert!(at.contains("/model-search/"), "the keyboard is at {at:?}");
}

/// Tab takes the keyboard out of a floated list, which closes it. The list lies after all else in
/// the order of Tab, so the keyboard goes back to the list's button.
#[test]
fn tab_leaves_a_floated_list_for_its_button() {
    let mut runtime = closed();
    for (button, name) in [("access", "Access"), ("model", "Model")] {
        press(&mut runtime, button);
        assert_eq!(open(&runtime).as_deref(), Some(name));
        for _ in 0..24 {
            if open(&runtime).is_none() {
                break;
            }
            runtime.key(KeyEvent::from(Key::Tab));
            settle(&mut runtime);
        }
        assert_eq!(open(&runtime), None, "{name}");
        let at = has_keyboard(&runtime);
        assert!(at.ends_with(button), "{name}: the keyboard is at {at:?}");
    }
}
