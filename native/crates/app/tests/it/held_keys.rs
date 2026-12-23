//! A key that is held, and a second press that comes at once, do not answer a question that was not
//! read. Rune presses nothing for a repeated key; what is left to the app is where the keyboard
//! is when the question is there.

use rune::{Key, KeyEvent, Mods, PhysicalInput, PhysicalKeyCode, Runtime};
use talia_native::app::App;

use crate::window::{actions, main_of};
use crate::{scene, settle};

const SPACE: PhysicalKeyCode = PhysicalKeyCode::Space;
const ENTER: PhysicalKeyCode = PhysicalKeyCode::Enter;

/// One press as the machine sends it; `repeat` for the ones that come while the key is down.
pub(crate) fn stroke(runtime: &mut Runtime<App>, code: PhysicalKeyCode, repeat: bool) {
    let key = match code {
        SPACE => Key::Text(" ".into()),
        ENTER => Key::Enter,
        _ => Key::Tab,
    };
    let input = PhysicalInput::Key {
        key: code,
        mods: Mods::default(),
        pressed: true,
        repeat,
        text: None,
        consumed_mods: Mods::default(),
    };
    runtime.physical_key_input(input, KeyEvent::from(key), None);
    settle(runtime);
}

pub(crate) fn has_the_keyboard(runtime: &Runtime<App>, key: &str) -> bool {
    let elements = runtime.elements();
    let focused = elements.iter().find(|element| element.focused);
    focused.is_some_and(|element| {
        let last = element.path.rsplit('/').next().unwrap_or_default();
        last.starts_with(key)
    })
}

pub(crate) fn tab_to(runtime: &mut Runtime<App>, key: &str) {
    for _ in 0..200 {
        stroke(runtime, PhysicalKeyCode::Tab, false);
        if has_the_keyboard(runtime, key) {
            return;
        }
    }
    panic!("Tab never reaches {key}");
}

fn asked(runtime: &Runtime<App>) -> bool {
    main_of(runtime).credit_asked().is_some()
}

fn sent(runtime: &Runtime<App>) -> usize {
    let used = |one: &&talia_native_client::Action| {
        matches!(one, talia_native_client::Action::Call { call, .. }
            if call.method == "provider.consumeResetCredit")
    };
    actions(runtime).iter().filter(used).count()
}

#[test]
fn a_held_or_second_key_does_not_use_a_credit() {
    let mut runtime = scene("usage-limits");
    tab_to(&mut runtime, "use-credit:0");
    stroke(&mut runtime, SPACE, false);
    assert!(asked(&runtime));
    assert!(has_the_keyboard(&runtime, "keep-credit"));
    for code in [SPACE, SPACE, ENTER, ENTER] {
        stroke(&mut runtime, code, true);
    }
    assert!(asked(&runtime) && sent(&runtime) == 0);
    // A second press says no, with either key.
    for code in [SPACE, ENTER] {
        stroke(&mut runtime, code, false);
        assert!(!asked(&runtime) && sent(&runtime) == 0);
        tab_to(&mut runtime, "use-credit:0");
        stroke(&mut runtime, SPACE, false);
        assert!(has_the_keyboard(&runtime, "keep-credit"));
    }
    // Held Return on the button that uses it does nothing; a press of its own does at once.
    tab_to(&mut runtime, "confirm-credit:");
    stroke(&mut runtime, ENTER, true);
    stroke(&mut runtime, SPACE, true);
    assert!(asked(&runtime) && sent(&runtime) == 0);
    stroke(&mut runtime, ENTER, false);
    assert_eq!(sent(&runtime), 1);
}

#[test]
fn a_double_click_does_not_use_a_credit() {
    let mut runtime = scene("usage-limits");
    let (x, y) = runtime.find("use-credit:0").expect("the button");
    for _ in 0..3 {
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(&mut runtime);
        assert!(asked(&runtime) && sent(&runtime) == 0);
    }
}
