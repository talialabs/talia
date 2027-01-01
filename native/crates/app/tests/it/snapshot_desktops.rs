//! The SnapShots page of a Linux desktop, with the desktop stood in by what the page is told of
//! it. Nothing of the machine is asked.

use rune::Runtime;
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::scenes;
use talia_native_client::snapshot::linux::Backend;

use crate::{scene, settle};

/// Everything said by the elements under `key`.
fn said(runtime: &Runtime<App>, key: &str) -> String {
    let all = runtime.elements().into_iter();
    let under = all.filter(|one| one.path.contains(key));
    let words: Vec<String> = under.filter_map(|one| one.accessible_name).collect();
    words.join(" | ")
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn there(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.elements().iter().any(|one| one.path.contains(key))
}

#[test]
fn both_sounds_can_be_played_in_a_narrow_window() {
    let mut runtime = crate::scene_in("snapshot-settings", (400.0, 1100.0), || scenes::NOW);
    settle(&mut runtime);
    for key in ["snap-shot-play-whoosh", "snap-shot-play-click"] {
        let all = runtime.elements();
        let one = all.iter().find(|one| one.key.as_deref() == Some(key));
        let [x, _, wide, _] = one.expect(key).rect;
        // The page's edge and that of the card are 16 each.
        assert!(
            x >= 32.0 && x + wide <= 368.0,
            "{key} from {x}, {wide} wide"
        );
    }
}

#[test]
fn kde_is_told_to_install_its_helper_from_the_page_and_the_set_up() {
    let mut runtime = scene("snapshot-settings-linux");
    settle(&mut runtime);
    let status = said(&runtime, "snap-shot-status");
    assert!(
        status.contains("Install the capture helper to continue"),
        "{status}"
    );
    let button = said(&runtime, "snap-shot-set-up");
    assert!(button.contains("Set up KDE Plasma capture"), "{button}");
    // KDE draws nothing over another app's window, and hands over no file that could stay.
    assert!(!there(&runtime, "snap-shot-flash"));
    assert!(!there(&runtime, "snap-shot-copies"));
    press(&mut runtime, "snap-shot-set-up");
    let dialog = said(&runtime, "snap-shot-setup");
    for words in [
        "Set up snapshots for KDE Plasma",
        "Allow snapshots",
        "Install helper",
    ] {
        assert!(dialog.contains(words), "{words}: {dialog}");
    }
    assert!(!there(&runtime, "snap-shot-done"));
}

#[test]
fn gnome_s_first_step_installs_the_extension_and_a_first_set_up_given_up_turns_it_off() {
    let mut runtime = scene("snapshot-settings-linux-gnome");
    settle(&mut runtime);
    let dialog = said(&runtime, "snap-shot-setup");
    for words in ["Install the extension", "Install extension", "Finish later"] {
        assert!(dialog.contains(words), "{words}: {dialog}");
    }
    press(&mut runtime, "snap-shot-later");
    assert!(!there(&runtime, "snap-shot-setup"));
    let status = said(&runtime, "snap-shot-status");
    assert!(status.contains("Turn this on"), "{status}");
}

/// The set-up lies over the window: Escape ends it as "Finish later" does, and leaves the settings.
#[test]
fn escape_ends_the_set_up_and_not_the_settings() {
    let mut runtime = scene("snapshot-settings-linux-gnome");
    settle(&mut runtime);
    assert!(there(&runtime, "snap-shot-setup"));
    runtime.key(rune::KeyEvent::from(rune::Key::Escape));
    settle(&mut runtime);
    assert!(!there(&runtime, "snap-shot-setup"));
    let status = said(&runtime, "snap-shot-status");
    assert!(status.contains("Turn this on"), "{status}");
}

/// It is its page's: another page of the settings is not covered by it.
#[test]
fn the_set_up_stays_on_its_page() {
    let mut runtime = scene("snapshot-settings-linux-gnome");
    settle(&mut runtime);
    let open = |runtime: &mut Runtime<App>, page: Page| {
        runtime.update(|app, _| app.main_mut().expect("main").open_settings(page));
        settle(runtime);
    };
    open(&mut runtime, Page::Providers);
    assert!(!there(&runtime, "snap-shot-setup"));
    open(&mut runtime, Page::SnapShots);
    assert!(there(&runtime, "snap-shot-setup"));
}

#[test]
fn niri_s_change_is_shown_line_by_line_before_it_is_saved() {
    let mut runtime = scene("snapshot-settings-linux-niri");
    settle(&mut runtime);
    let dialog = said(&runtime, "snap-shot-setup");
    for words in [
        "Review the change below, then save your shortcut.",
        "talia-native",
        "Save shortcut",
        "/home/keeper/.config/niri/config.kdl",
    ] {
        assert!(dialog.contains(words), "{words}: {dialog}");
    }
    // Nothing is in the config yet.
    assert!(!dialog.contains("Shortcut saved"), "{dialog}");
    press(&mut runtime, "snap-shot-cancel");
    assert!(!there(&runtime, "snap-shot-diff"));
    assert!(there(&runtime, "snap-shot-review-changes"));
    // The line by hand is under "Advanced".
    assert!(!there(&runtime, "snap-shot-binding"));
    press(&mut runtime, "snap-shot-advanced");
    assert!(there(&runtime, "snap-shot-binding"));
    assert!(there(&runtime, "snap-shot-copy"));
}

#[test]
fn a_desktop_that_hands_over_files_is_told_that_a_copy_may_stay() {
    let mut runtime = scene("snapshot-settings-linux");
    runtime.update(|app, _| {
        let desktop = app.snap.linux.desktop.as_mut().expect("a desktop");
        desktop.backend = Some(Backend::Picker);
        desktop.kde = None;
    });
    settle(&mut runtime);
    let note = said(&runtime, "snap-shot-copies");
    assert!(note.contains("may keep a copy"), "{note}");
}
