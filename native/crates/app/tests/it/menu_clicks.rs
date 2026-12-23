//! A row of a list that hangs on a field, pressed as a person presses it: down, a frame, up. A
//! click in one step hides a list that goes when the press takes the caret out of its field.

use rune::Runtime;
use talia_native::app::App;

use crate::window::main_of;
use crate::{FRAME, scene, settle};

/// Presses the pointer on `key`, lets the window draw and lets go.
fn person_clicks(runtime: &mut Runtime<App>, key: &str) {
    let found = runtime.elements().into_iter();
    let mut found = found.filter(|one| one.key.as_deref() == Some(key));
    let [x, y, width, height] = found.next().unwrap_or_else(|| panic!("no {key}")).rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    runtime.frame(FRAME);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    settle(runtime);
    runtime.pointer_up(x, y);
    settle(runtime);
}

fn has_caret(runtime: &Runtime<App>, key: &str) -> bool {
    let elements = runtime.elements();
    let focused = elements.iter().find(|one| one.focused);
    focused.is_some_and(|one| one.path.contains(&format!("/{key}/")))
}

/// The keys of the elements that begin with `prefix`, in the order they are drawn.
fn keys(runtime: &Runtime<App>, prefix: &str) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    let keys = elements.filter_map(|one| one.key);
    let keys = keys.filter(|key| key.starts_with(prefix));
    keys.map(|key| key.to_string()).collect()
}

#[test]
fn a_row_of_the_message_fields_menus_is_chosen_by_a_click() {
    for name in ["files", "at", "commands", "skills", "references"] {
        let mut runtime = scene(name);
        person_clicks(&mut runtime, "message");
        assert!(has_caret(&runtime, "message"), "{name}: no caret");
        let rows = keys(&runtime, "suggestion:");
        let row = rows.get(1).or(rows.first());
        let row = row.unwrap_or_else(|| panic!("{name}: no rows"));
        let before = main_of(&runtime).draft.text.clone();
        person_clicks(&mut runtime, row);
        let after = main_of(&runtime).draft.text.clone();
        assert_ne!(after, before, "{name}: {row}");
        assert!(has_caret(&runtime, "message"), "{name}: the caret is gone");
    }
}
