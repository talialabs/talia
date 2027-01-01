//! The list of pull requests with no rows, and the ways on from there.

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::{App, settings};
use talia_native::pulls_empty_scenes::{answer, bare};
use talia_native::{issues_scenes, scenes};
use talia_native_client::pull_list::ListState;
use talia_native_client::{NOT_CONNECTED, NOT_REACHED, Refusal};

use crate::pulls::{press, says as shown};
use crate::window::main_of;
use crate::{scene, settle};

fn filter(runtime: &Runtime<App>) -> &talia_native_client::pull_list::Filter {
    main_of(runtime).pulls.filter()
}

#[test]
fn nothing_open_offers_every_pull_request() {
    let mut runtime = scene("pulls-empty");
    assert!(shown(&runtime, "No open pull requests"));
    press(&mut runtime, "pull-show-all");
    assert_eq!(filter(&runtime).state, ListState::All);
}

#[test]
fn filters_that_match_nothing_are_said_and_cleared() {
    let mut runtime = scene("pulls-empty-filtered");
    assert!(shown(&runtime, "Author is mara. Checks are failing."));
    press(&mut runtime, "pull-clear-filters");
    assert_eq!(filter(&runtime).author, None);
    assert_eq!(filter(&runtime).checks, None);
}

#[test]
fn a_search_that_finds_nothing_can_be_cleared() {
    let mut runtime = scene("pulls-empty-search");
    assert!(shown(&runtime, "Nothing matches “lantern”"));
    press(&mut runtime, "pull-clear-search");
    assert_eq!(main_of(&runtime).pulls.search.text, "");
}

#[test]
fn hosts_that_are_signed_out_lead_to_the_settings() {
    let mut runtime = scene("pulls-signed-out");
    assert!(shown(&runtime, "Sign in to GitHub"));
    assert!(!shown(&runtime, "No open pull requests"));
    press(&mut runtime, "pull-sign-in-settings");
    assert_eq!(
        main_of(&runtime).settings_page(),
        Some(settings::Page::SourceControl)
    );
}

fn heard(runtime: &mut Runtime<App>, listing: &Value) {
    runtime.update(|app, _| answer(app.main_mut().expect("the main screen"), listing));
    settle(runtime);
}

/// The server has forgotten what it read: the lists are asked for next.
fn forgotten(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        issues_scenes::answer(main, "pullRequests.invalidate", Ok(Value::Null));
    });
    settle(runtime);
}

fn holds(runtime: &Runtime<App>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.focused && one.key.as_deref() == Some(key))
}

#[test]
fn checking_again_keeps_the_page_and_the_keyboard_on_its_button() {
    for name in ["pulls-empty", "pulls-signed-out", "pulls-empty-search"] {
        let listing = bare(name != "pulls-signed-out");
        let mut runtime = scene(name);
        runtime.update(|_, tx| tx.focus("pull-check-again", true));
        runtime.key(KeyEvent::from(Key::Enter));
        settle(&mut runtime);
        let checks = |runtime: &Runtime<App>, when: &str| {
            assert!(runtime.find("pull-notice").is_some(), "{name}, {when}");
            assert!(runtime.find("pull-loading").is_none(), "{name}, {when}");
            assert!(shown(runtime, "Checking…"), "{name}, {when}");
            assert!(holds(runtime, "pull-check-again"), "{name}, {when}");
        };
        checks(&runtime, "before the server forgot");
        forgotten(&mut runtime);
        checks(&runtime, "while it is read");
        heard(&mut runtime, &listing);
        assert!(shown(&runtime, "Check again"), "{name}");
        assert!(!shown(&runtime, "Checking…"), "{name}");
        assert!(holds(&runtime, "pull-check-again"), "{name}");
    }
}

#[test]
fn an_empty_page_that_is_opened_again_stays() {
    let mut runtime = scene("pulls-empty");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_page(Page::Issues);
        main.open_page(Page::Pulls);
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).pulls.loading());
    assert!(shown(&runtime, "No open pull requests"));
    assert!(runtime.find("pull-loading").is_none());
}

#[test]
fn an_answer_to_another_question_is_not_shown_as_an_empty_list() {
    let mut runtime = scene("pulls-empty");
    press(&mut runtime, "pull-show-all");
    assert!(runtime.find("pull-loading").is_some());
    assert!(runtime.find("pull-notice").is_none());
    heard(&mut runtime, &bare(true));
    assert!(shown(&runtime, "No pull requests match"));
}

#[test]
fn while_one_types_nothing_says_that_the_hosts_were_searched() {
    let mut runtime = scene("pulls-empty");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.pulls.search.replace_text("lantern".to_owned());
        main.pull_search_typed(scenes::NOW);
    });
    settle(&mut runtime);
    assert!(main_of(&runtime).pulls.search_due().is_some());
    assert!(!shown(&runtime, "Nothing matches"));
    assert!(shown(&runtime, "Searching every host for “lantern”"));
    runtime.update(|app, _| app.main_mut().expect("the main screen").send_pull_search());
    settle(&mut runtime);
    assert!(shown(&runtime, "Searching every host for “lantern”"));
    heard(&mut runtime, &bare(true));
    assert!(shown(&runtime, "Nothing matches “lantern”"));
}

#[test]
fn more_to_read_is_offered_once_and_keeps_the_keyboard() {
    let mut cut = bare(true);
    cut["truncated"] = json!(true);
    let offered = |runtime: &Runtime<App>| {
        let all = runtime.elements().into_iter();
        all.filter(|one| {
            one.key
                .as_deref()
                .is_some_and(|key| ["pull-more", "pull-empty-more"].contains(&key))
        })
        .filter_map(|one| one.key)
        .collect::<Vec<_>>()
    };
    let mut runtime = scene("pulls-empty");
    press(&mut runtime, "pull-check-again");
    forgotten(&mut runtime);
    heard(&mut runtime, &cut);
    assert_eq!(offered(&runtime), ["pull-empty-more"]);
    runtime.update(|_, tx| tx.focus("pull-empty-more", true));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(shown(&runtime, "Loading…"));
    assert!(shown(&runtime, "No open pull requests"));
    assert!(holds(&runtime, "pull-empty-more"));

    // A search has no button of its own for it: there it stays under the notice.
    let mut runtime = scene("pulls-empty-search");
    press(&mut runtime, "pull-check-again");
    forgotten(&mut runtime);
    heard(&mut runtime, &cut);
    assert_eq!(offered(&runtime), ["pull-more"]);
}

#[test]
fn a_check_whose_answer_is_lost_gives_its_button_back() {
    let mut runtime = scene("pulls-empty");
    press(&mut runtime, "pull-check-again");
    assert!(main_of(&runtime).pulls.checks_again());
    for method in ["pullRequests.invalidate", "pullRequests.list"] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            // The page that asked is gone by the time the connection is.
            main.open_page(Page::Issues);
            let lost = Refusal {
                tag: NOT_REACHED.to_owned(),
                text: NOT_CONNECTED.to_owned(),
            };
            issues_scenes::answer(main, method, Err(lost));
        });
        settle(&mut runtime);
    }
    assert!(!main_of(&runtime).pulls.checks_again());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_page(Page::Pulls);
    });
    heard(&mut runtime, &bare(true));
    press(&mut runtime, "pull-check-again");
    assert!(main_of(&runtime).pulls.checks_again());
}
