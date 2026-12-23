//! The list of pull requests: the pasted address, the key that copies, labels that fold and a
//! read that failed.

use rune::{Key, KeyEvent, Mods, Runtime};
use talia_native::app::{App, settings};
use talia_native::pull_list_rest_scenes;

use crate::pulls::{press, row, says as shown};
use crate::window::main_of;
use crate::{enter, scene, settle};

fn copy_link(runtime: &mut Runtime<App>) -> Option<String> {
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        shift: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent {
        key: Key::Command('c'),
        mods,
    });
    settle(runtime);
    runtime.take_copy_request().map(|write| write.to_string())
}

#[test]
fn a_pasted_address_and_return_open_its_request_and_the_key_copies_its_link() {
    let mut runtime = scene("pulls-labels-folded");
    assert_eq!(copy_link(&mut runtime), None);
    press(&mut runtime, "pull-search");
    enter(
        &mut runtime,
        "gh pr checkout https://github.com/Harbour/Lighthouse/pull/42",
    );
    settle(&mut runtime);
    let chosen = main_of(&runtime).pulls.chosen().expect("one beside");
    assert_eq!(chosen.number, 42);
    assert_eq!(chosen.repository, "Harbour/Lighthouse");
    assert_eq!(main_of(&runtime).pulls.search.text, "");
    assert_eq!(
        copy_link(&mut runtime).as_deref(),
        Some("https://github.com/Harbour/Lighthouse/pull/42")
    );
}

#[test]
fn a_number_is_searched_for() {
    let mut runtime = scene("pulls-labels-folded");
    press(&mut runtime, "pull-search");
    enter(&mut runtime, "42");
    settle(&mut runtime);
    assert!(main_of(&runtime).pulls.chosen().is_none());
    assert_eq!(main_of(&runtime).pulls.search.text, "42");
}

#[test]
fn labels_past_three_fold_into_a_number_that_names_them() {
    let mut runtime = scene("pulls-labels-folded");
    assert!(runtime.find(&row(44)).is_some());
    assert!(shown(&runtime, "2 more labels: docs, stale"));
}

#[test]
fn a_read_that_fails_over_rows_keeps_them_and_leads_to_the_settings() {
    let mut runtime = scene("pulls-stale");
    assert!(shown(&runtime, "Showing the last pull requests loaded."));
    assert!(runtime.find(&row(44)).is_some());
    press(&mut runtime, "pulls-error-settings");
    assert_eq!(
        main_of(&runtime).settings_page(),
        Some(settings::Page::SourceControl)
    );
}

#[test]
fn a_read_that_fails_with_nothing_offers_retry_and_the_settings() {
    let runtime = scene("pulls-refused");
    assert!(shown(&runtime, "Could not load pull requests"));
    assert!(runtime.find("pulls-retry").is_some());
    assert!(runtime.find("pulls-error-settings").is_some());
}

#[test]
fn a_list_at_its_longest_says_to_narrow_the_search() {
    let mut runtime = scene("pulls-labels-folded");
    let mut listing = pull_list_rest_scenes::many_labels();
    listing["truncated"] = serde_json::json!(true);
    for _ in 0..40 {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.more_pulls();
            talia_native::pulls_empty_scenes::answer(main, &listing);
        });
        settle(&mut runtime);
    }
    assert!(runtime.find("pull-more").is_none());
    assert!(shown(&runtime, "Narrow your search to find more"));
}
