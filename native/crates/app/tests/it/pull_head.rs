//! The header of a pull request's page.

use rune::{Runtime, clipboard};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::pages::Page;
use talia_native::pull_head_scenes::detail;
use talia_native_client::Refusal;

use crate::pulls::{asked, press, says};
use crate::window::main_of;
use crate::{scene, settle};

fn answered(runtime: &mut Runtime<App>, value: Result<serde_json::Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    talia_native::issues_scenes::answer(main, "pullRequests.linkedThreads", value);
    settle(runtime);
}

#[test]
fn the_header_says_where_it_is_who_changed_it_and_copies_its_head() {
    let mut runtime = scene("pull-head");
    for words in [
        "Open Harbour/Lighthouse repository",
        "Open pull request #44 on host",
        "Private",
        "2d ago",
        "Copy pull request branch: work/44",
    ] {
        assert!(says(&runtime, words), "{words}");
    }
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    press(&mut runtime, "pull-head-branch");
    assert_eq!(board.text().expect("a copy").to_string(), "work/44");
    assert!(says(&runtime, "Branch name copied"));
}

#[test]
fn the_linked_threads_are_counted_and_one_is_opened_from_the_list() {
    let mut runtime = scene("pull-head");
    let sent = asked(&runtime, "pullRequests.linkedThreads");
    assert_eq!(
        sent.first(),
        Some(&json!({"projectId": "p1", "host": "github.com",
            "repository": "Harbour/Lighthouse", "number": 44}))
    );
    assert!(says(&runtime, "Linked from 2 threads"));
    press(&mut runtime, "pull-threads");
    let first = main_of(&runtime)
        .view
        .shell
        .threads
        .iter()
        .find(|row| row.listed)
        .map(|row| row.id.clone())
        .expect("a thread");
    press(&mut runtime, &format!("pull-thread:{first}"));
    assert_eq!(main_of(&runtime).thread_id(), Some(first.as_str()));
    assert_ne!(main_of(&runtime).page(), Some(Page::Pulls));
}

#[test]
fn a_count_that_could_not_be_read_is_asked_for_again() {
    let mut runtime = scene("pull-head");
    press(&mut runtime, "pull-refresh");
    answered(
        &mut runtime,
        Err(Refusal {
            tag: "PullRequestError".to_owned(),
            text: "no".to_owned(),
        }),
    );
    // What was read before stays beside the failure.
    assert!(says(&runtime, "Linked from 2 threads"));
    let before = asked(&runtime, "pullRequests.linkedThreads").len();
    press(&mut runtime, "pull-threads");
    assert_eq!(
        asked(&runtime, "pullRequests.linkedThreads").len(),
        before + 1
    );
    answered(&mut runtime, Ok(json!({"threads": []})));
    assert!(runtime.find("pull-threads").is_none());
}

#[test]
fn the_short_header_stays_once_the_whole_one_is_scrolled_away() {
    let mut runtime = scene("pull-head");
    assert!(runtime.find("pull-short").is_none());
    let (x, y, ..) = runtime.find("pull-head-branch").expect("the head");
    runtime.wheel(x, y, -600.0);
    settle(&mut runtime);
    assert!(runtime.find("pull-short").is_some());
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    press(&mut runtime, "pull-short-branch");
    assert_eq!(board.text().expect("a copy").to_string(), "work/44");
    runtime.wheel(x, y, 600.0);
    settle(&mut runtime);
    assert!(runtime.find("pull-short").is_none());
}
