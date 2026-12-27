//! What stands at the foot of the sidebar while an update goes on, and the list over it.

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::app::everything::capsule::{Act, Tone};
use talia_native::app::settings::Page;

use crate::updates::{label, press};
use crate::window::main_of;
use crate::{scene, settle};

fn has(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

/// The words that are drawn in it. The whole sentence is its label.
fn drawn(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements
        .filter(|one| one.path.split('/').any(|part| part == "update-capsule"))
        .filter_map(|one| one.text)
        .map(|text| text.to_string())
        .collect()
}

fn wide(runtime: &Runtime<App>) -> f32 {
    let elements = runtime.elements().into_iter();
    let mut capsule = elements.filter(|one| one.key.as_deref() == Some("update-capsule"));
    capsule.next().expect("the capsule").rect[2]
}

#[test]
fn each_state_is_said_in_the_words_of_the_web_app() {
    for (name, words, tone, act) in [
        (
            "updates-machines-running",
            "0 of 3 updated",
            Tone::Plain,
            None,
        ),
        ("updates-downloading", "Downloading 40%", Tone::Plain, None),
        (
            "updates-restart-wide",
            "Restart in 5s",
            Tone::Plain,
            Some(Act::Later),
        ),
        ("updates-restarting-wide", "Restarting…", Tone::Plain, None),
        (
            "updates-failed",
            "Harbour failed",
            Tone::Failed,
            Some(Act::Retry),
        ),
        // These two are talia's own.
        (
            "updates-restart-agents-wide",
            "Waits for 2 agents",
            Tone::Plain,
            None,
        ),
        ("updates-waits", "Waits for 6 agents", Tone::Plain, None),
    ] {
        let runtime = scene(name);
        let shown = runtime.state.capsule().expect(name);
        assert_eq!((shown.label.as_str(), shown.tone), (words, tone), "{name}");
        assert_eq!(shown.act, act, "{name}");
        assert!(!has(&runtime, "updates-card"), "{name}");
        // Nor does the question come up when the restart begins: nobody is asked any more.
        assert!(!has(&runtime, "update-question"), "{name}");
        assert!(main_of(&runtime).notices_said().is_empty(), "{name}");
    }
}

#[test]
fn a_machine_that_takes_long_is_named_with_its_time() {
    let runtime = scene("updates-slow");
    let shown = runtime.state.capsule().expect("the capsule");
    assert_eq!((shown.label.as_str(), shown.tone), ("Harbour", Tone::Slow));
    assert_eq!(shown.elapsed.as_deref(), Some("4m"));
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("Harbour downloading 4m")
    );
    assert_eq!(drawn(&runtime), ["Harbour", "4m"]);
    let said: Vec<String> = { runtime.state.capsule_lines().into_iter() }
        .map(|line| format!("{}: {}", line.who, line.says))
        .collect();
    assert_eq!(
        said,
        [
            "This app: restarts after the servers",
            "Lighthouse: downloading 1m",
            "Harbour: downloading 4m",
            "Attic: restarting 2m",
        ]
    );
}

#[test]
fn a_narrow_sidebar_has_a_circle_with_the_seconds_or_the_sign() {
    let runtime = scene("updates-restart-wide");
    assert_eq!(drawn(&runtime), ["Restart in 5s", "Later"]);
    // As wide as the sidebar is at first.
    let runtime = scene("updates-restart-foot");
    assert_eq!(drawn(&runtime), ["5s", "Later"]);
    let runtime = scene("updates-restart-narrow");
    assert_eq!(drawn(&runtime), ["5s"]);
    assert!((wide(&runtime) - 32.0).abs() < 0.5, "{}", wide(&runtime));
    assert!(!has(&runtime, "update-capsule:Later"));
    for name in ["updates-slow-narrow", "updates-failed-narrow"] {
        let runtime = scene(name);
        assert!(drawn(&runtime).is_empty(), "{name}");
        assert!((wide(&runtime) - 32.0).abs() < 0.5, "{name}");
    }
}

/// A screen reader hears it once: that element stays the same while the seconds go.
#[test]
fn the_countdown_is_said_once() {
    let runtime = scene("updates-restart");
    let said: Vec<String> = { runtime.elements().into_iter() }
        .filter(|one| one.role == "status" && one.path.contains("update"))
        .filter_map(|one| one.label)
        .collect();
    assert_eq!(said, ["This app restarts in a few seconds."]);
}

/// The capsule says it for all machines, as in the web app, which has no such card.
#[test]
fn the_card_of_one_server_is_not_there_beside_the_capsule() {
    let runtime = scene("updates-machines-running");
    assert!(has(&runtime, "update-capsule"));
    assert!(!has(&runtime, "update-stage"));
}

#[test]
fn the_list_opens_and_closes_with_the_same_press_and_with_escape() {
    let mut runtime = scene("updates-restart-narrow");
    assert!(!has(&runtime, "updates-list"));
    press(&mut runtime, "release");
    assert!(has(&runtime, "updates-list") && has(&runtime, "updates-later"));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!has(&runtime, "updates-list"));
    let focused = { runtime.elements().into_iter() }.find(|one| one.focused);
    assert_eq!(focused.and_then(|one| one.key).as_deref(), Some("release"));
    // It stopped nothing.
    assert!(runtime.state.updater.versions.waits());
    for open in [true, false] {
        press(&mut runtime, "release");
        assert_eq!(has(&runtime, "updates-list"), open);
    }
}

#[test]
fn the_list_goes_with_the_sidebar() {
    let mut runtime = scene("updates-restart-foot");
    press(&mut runtime, "release");
    for hidden in [true, false] {
        runtime.update(|app, _| app.main_mut().expect("main").sidebar_hidden = hidden);
        settle(&mut runtime);
        assert!(!has(&runtime, "updates-list"));
        assert_eq!(main_of(&runtime).notices_said().len(), usize::from(hidden));
    }
}

/// By the keyboard, whose button is gone after it.
#[test]
fn after_later_the_keyboard_is_at_the_arrow() {
    let mut runtime = scene("updates-restart-wide");
    let focused = |runtime: &Runtime<App>| {
        let one = { runtime.elements().into_iter() }.find(|one| one.focused);
        one.and_then(|one| one.key)
    };
    for _ in 0..200 {
        if focused(&runtime).as_deref() == Some("update-capsule:Later") {
            break;
        }
        runtime.key(KeyEvent::from(Key::Tab));
        settle(&mut runtime);
    }
    assert_eq!(focused(&runtime).as_deref(), Some("update-capsule:Later"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(!has(&runtime, "update-capsule"));
    assert_eq!(focused(&runtime).as_deref(), Some("release"));
}

/// The settings of the welcome have a sidebar with its foot.
#[test]
fn in_the_settings_of_the_welcome_the_foot_says_it_and_no_message() {
    let mut runtime = scene("updates-restart-foot");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.first_run.welcome = Some(Default::default());
        main.open_settings(Page::About);
    });
    settle(&mut runtime);
    assert!(has(&runtime, "update-capsule"));
    assert!(main_of(&runtime).notices_said().is_empty());
}

#[test]
fn updates_that_wait_for_agents_can_be_called_off() {
    let mut runtime = scene("updates-waits");
    press(&mut runtime, "updates-wait-no-more");
    assert!(!runtime.state.everything.waits());
    assert!(!has(&runtime, "update-capsule") && !has(&runtime, "updates-list"));
    // The arrow is back.
    assert_eq!(
        label(&runtime, "release").as_deref(),
        Some("Update 4 machines")
    );
}

/// The restart was chosen on the About page, and waits, while another machine is behind.
#[test]
fn other_machines_can_be_updated_while_the_restart_waits() {
    let mut runtime = scene("updates-machines");
    runtime.update(|app, _| {
        app.close_updates();
        app.restart_when_free(Default::default());
    });
    settle(&mut runtime);
    assert!(runtime.state.updater.versions.waits());
    press(&mut runtime, "release");
    press(&mut runtime, "updates-others");
    assert!(has(&runtime, "updates-card") && !has(&runtime, "updates-list"));
}
