//! The dialogs made of the shared part: a press beside one, and a window that is very small. What the
//! part itself does is proved in `talia-native-parts`.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::app::issues::IssueViews;
use talia_native::scenes;

use crate::starts::press_beside;
use crate::{scene, scene_in, settle};

/// The one of that name, whatever its key says behind a colon.
fn seen(runtime: &Runtime<App>, name: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter().filter(|one| !one.exiting);
    all.find(|one| one.key.as_deref().and_then(|key| key.split(':').next()) == Some(name))
}

fn empties(runtime: &mut Runtime<App>, field: &str) {
    runtime.click(field);
    runtime.key(KeyEvent::from(Key::End));
    for _ in 0..40 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    settle(runtime);
}

#[test]
fn a_press_beside_closes_what_holds_nothing_typed() {
    for (name, dialog) in [
        ("handoff", "handoff-dialog"),
        ("publish-done", "publish-dialog"),
        ("shortcut-sheet", "shortcut-sheet"),
        ("usage-model", "usage-model"),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        assert!(seen(&runtime, dialog).is_some(), "{name}");
        press_beside(&mut runtime);
        assert!(seen(&runtime, dialog).is_none(), "{name}: it stays");
    }
}

#[test]
fn a_press_beside_loses_nothing_that_was_typed() {
    let mut runtime = scene("add-secret");
    press_beside(&mut runtime);
    assert!(seen(&runtime, "add-secret").is_some(), "the secret is lost");

    crate::still::forget();
    let mut runtime = scene("publish");
    press_beside(&mut runtime);
    assert!(
        seen(&runtime, "publish-dialog").is_some(),
        "the name is lost"
    );
    empties(&mut runtime, "publish-name");
    press_beside(&mut runtime);
    assert!(seen(&runtime, "publish-dialog").is_none(), "it stays");
}

#[test]
fn a_press_beside_a_view_s_name_closes_it_only_as_it_was_offered() {
    let mut runtime = scene("issues");
    let open = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.name_view::<IssueViews>(false);
        settle(runtime);
        assert!(seen(runtime, "view-dialog").is_some());
    };
    open(&mut runtime);
    runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    settle(&mut runtime);
    press_beside(&mut runtime);
    assert!(seen(&runtime, "view-dialog").is_some(), "the name is lost");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(seen(&runtime, "view-dialog").is_none());
    open(&mut runtime);
    press_beside(&mut runtime);
    assert!(seen(&runtime, "view-dialog").is_none(), "it stays");
}

/// A question is left with a button or Escape alone.
#[test]
fn a_press_beside_a_question_does_nothing() {
    for (name, card) in [
        ("join-question", "join-card"),
        ("usage-credit", "reset-credit"),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        press_beside(&mut runtime);
        assert!(seen(&runtime, card).is_some(), "{name}");
    }
}

#[test]
fn every_button_of_a_foot_is_in_the_smallest_window() {
    let small = (400.0, 360.0);
    for (name, card, buttons) in [
        ("add-secret", "add-secret", ["secret-cancel", "secret-add"]),
        (
            "handoff",
            "handoff-dialog",
            ["handoff-cancel", "handoff-move"],
        ),
        (
            "publish",
            "publish-dialog",
            ["publish-cancel", "publish-submit"],
        ),
        (
            "publish-done",
            "publish-dialog",
            ["publish-open", "publish-close"],
        ),
        ("join-question", "join-card", ["join-later", "join-add"]),
        (
            "join-question-no-match",
            "join-card",
            ["join-later", "join-reject"],
        ),
        (
            "usage-credit",
            "reset-credit",
            ["keep-credit", "confirm-credit"],
        ),
        (
            "usage-model",
            "usage-model",
            ["usage-model-close", "usage-model-set-price"],
        ),
        (
            "shortcut-sheet",
            "shortcut-sheet",
            ["shortcut-sheet-close"; 2],
        ),
    ] {
        crate::still::forget();
        let runtime = scene_in(name, small, || scenes::NOW);
        for key in [card].into_iter().chain(buttons) {
            let one = seen(&runtime, key).unwrap_or_else(|| panic!("{name}: no {key}"));
            let [x, y, wide, high] = one.rect;
            let inside = x >= 0.0 && y >= 0.0 && x + wide <= small.0 && y + high <= small.1;
            assert!(inside, "{name}: {key} at {:?}", one.rect);
            let whole = { one.rect.iter().zip(one.visible) }.all(|(a, b)| (a - b).abs() < 1.0);
            assert!(whole, "{name}: {key} is cut to {:?}", one.visible);
        }
    }
}
