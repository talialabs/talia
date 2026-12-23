//! The list of pull requests with no rows, and the ways on from there.

use rune::Runtime;
use talia_native::app::{App, settings};
use talia_native_client::pull_list::ListState;

use crate::pulls::{press, says as shown};
use crate::scene;
use crate::window::main_of;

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
