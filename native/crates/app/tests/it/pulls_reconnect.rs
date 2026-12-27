//! What the pull requests page could not read for want of a connection is read again, by itself
//! and once, when the server is reached anew.

use rune::{Key, KeyEvent, Runtime};
use serde_json::Value;
use talia_native::app::pages::Page;
use talia_native::app::{App, poll};
use talia_native::{issues_scenes, pull_code_scenes, pulls_scenes, scenes};
use talia_native_client::connection::State as Connection;
use talia_native_client::pull_code::DIFF;
use talia_native_client::{NOT_CONNECTED, NOT_REACHED, Refusal};

use crate::pulls::{asked, heard, press, says};
use crate::{scene, settle};

const INVALIDATE: &str = "pullRequests.invalidate";
const LIST: &str = "pullRequests.list";

fn connected(runtime: &mut Runtime<App>, connected: bool) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        let mut view = main.view.clone();
        view.connection = if connected {
            Connection::Connected { failures: 0 }
        } else {
            Connection::Connecting { failures: 1 }
        };
        main.show_at_once(view);
    });
    settle(runtime);
}

/// The newest request of this method gets no connection.
fn lose(runtime: &mut Runtime<App>, method: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    let refusal = Refusal {
        tag: NOT_REACHED.to_owned(),
        text: NOT_CONNECTED.to_owned(),
    };
    issues_scenes::answer(main, method, Err(refusal));
    settle(runtime);
}

fn count(runtime: &Runtime<App>, method: &str) -> usize {
    asked(runtime, method).len()
}

/// The app looks at what is due.
fn looked(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// The connection goes and comes, with nothing lost of the pull request: what the server says of it
/// now is read once, and nothing is made to be forgotten for it.
fn asks_only_what_is_new(runtime: &mut Runtime<App>) {
    let pull = [INVALIDATE, DIFF, "pullRequests.detail"];
    let [invalidated, diffs, details] = pull.map(|one| count(runtime, one));
    for there in [false, true] {
        connected(runtime, there);
        looked(runtime);
    }
    let now = pull.map(|one| count(runtime, one));
    assert_eq!(now, [invalidated, diffs, details + 1]);
}

fn answer_page(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    scenes::answer_pull(
        main,
        &pull_code_scenes::detail(),
        &pull_code_scenes::activity(),
    );
    settle(runtime);
}

#[test]
fn a_list_lost_with_the_connection_is_read_again_once_it_is_back() {
    let mut runtime = scene("light");
    press(&mut runtime, "open-pulls");
    connected(&mut runtime, false);
    lose(&mut runtime, LIST);
    assert!(says(&runtime, NOT_CONNECTED));
    press(&mut runtime, "pull-search");
    runtime.key(KeyEvent::from(Key::Text("lamp".to_owned())));
    settle(&mut runtime);

    let lists = count(&runtime, LIST);
    connected(&mut runtime, true);
    assert_eq!(count(&runtime, LIST), lists + 1);
    let main = runtime.state.main_mut().expect("main");
    pulls_scenes::answer(main);
    settle(&mut runtime);
    assert!(!says(&runtime, NOT_CONNECTED));
    let main = runtime.state.main_mut().expect("main");
    assert_eq!(main.pulls.search.text, "lamp");
}

#[test]
fn a_page_lost_with_the_connection_is_read_again_once_it_is_back() {
    let mut runtime = scene("pulls-chosen");
    let main = runtime.state.main_mut().expect("main");
    main.open_page(Page::Pulls);
    answer_page(&mut runtime);
    let main = runtime.state.main_mut().expect("main");
    main.refresh_pull();
    connected(&mut runtime, false);
    lose(&mut runtime, INVALIDATE);
    lose(&mut runtime, "pullRequests.detail");
    lose(&mut runtime, "pullRequests.activity");
    assert!(says(&runtime, NOT_CONNECTED));

    // Looked at something else while the connection comes back: read when it is shown again.
    let main = runtime.state.main_mut().expect("main");
    main.open_page(Page::Issues);
    settle(&mut runtime);
    let before = count(&runtime, INVALIDATE);
    connected(&mut runtime, true);
    let main = runtime.state.main_mut().expect("main");
    main.open_page(Page::Pulls);
    settle(&mut runtime);
    assert_eq!(count(&runtime, INVALIDATE), before + 1);
    heard(&mut runtime, INVALIDATE, Value::Null);
    answer_page(&mut runtime);
    assert!(!says(&runtime, NOT_CONNECTED));
    let main = runtime.state.main_mut().expect("main");
    assert!(main.pull_page().is_some_and(|page| page.fresh));
    asks_only_what_is_new(&mut runtime);

    // And where it is in front, at once.
    let main = runtime.state.main_mut().expect("main");
    main.refresh_pull();
    connected(&mut runtime, false);
    lose(&mut runtime, INVALIDATE);
    lose(&mut runtime, "pullRequests.detail");
    lose(&mut runtime, "pullRequests.activity");
    let before = count(&runtime, INVALIDATE);
    connected(&mut runtime, true);
    assert_eq!(count(&runtime, INVALIDATE), before + 1);
}

#[test]
fn a_connection_that_came_back_between_two_looks_is_a_new_one_too() {
    let mut runtime = scene("pulls-chosen");
    let main = runtime.state.main_mut().expect("main");
    main.open_page(Page::Pulls);
    answer_page(&mut runtime);
    looked(&mut runtime);
    let before = count(&runtime, "pullRequests.detail");
    looked(&mut runtime);
    assert_eq!(count(&runtime, "pullRequests.detail"), before);
    connected(&mut runtime, false);
    connected(&mut runtime, true);
    looked(&mut runtime);
    assert_eq!(count(&runtime, "pullRequests.detail"), before + 1);
}

#[test]
fn a_page_that_is_read_again_as_it_was_lost_is_not_read_twice() {
    let mut runtime = scene("pulls-chosen");
    let main = runtime.state.main_mut().expect("main");
    main.open_page(Page::Pulls);
    answer_page(&mut runtime);
    looked(&mut runtime);
    let main = runtime.state.main_mut().expect("main");
    main.refresh_pull();
    connected(&mut runtime, false);
    lose(&mut runtime, INVALIDATE);
    lose(&mut runtime, "pullRequests.detail");
    lose(&mut runtime, "pullRequests.activity");
    looked(&mut runtime);
    let read = ["pullRequests.detail", "pullRequests.activity"];
    let before = read.map(|one| count(&runtime, one));
    connected(&mut runtime, true);
    looked(&mut runtime);
    heard(&mut runtime, INVALIDATE, Value::Null);
    answer_page(&mut runtime);
    looked(&mut runtime);
    assert_eq!(
        read.map(|one| count(&runtime, one)),
        before.map(|one| one + 1)
    );
}

#[test]
fn the_code_tab_lost_with_the_connection_is_read_again_once_it_is_back() {
    let mut runtime = scene("light");
    runtime.update(|app, _| pull_code_scenes::open(app, false));
    settle(&mut runtime);
    connected(&mut runtime, false);
    lose(&mut runtime, INVALIDATE);
    lose(&mut runtime, "pullRequests.filesViewed");
    assert!(says(&runtime, NOT_CONNECTED));

    let marks = count(&runtime, "pullRequests.filesViewed");
    connected(&mut runtime, true);
    let main = runtime.state.main_mut().expect("main");
    pull_code_scenes::answer(main);
    settle(&mut runtime);
    assert!(count(&runtime, "pullRequests.filesViewed") > marks);
    assert!(!says(&runtime, NOT_CONNECTED));
    let main = runtime.state.main_mut().expect("main");
    assert!(
        main.pull_code()
            .is_some_and(|code| !code.files().is_empty())
    );
    // The page was read anew as well.
    answer_page(&mut runtime);
    asks_only_what_is_new(&mut runtime);
}

#[test]
fn a_review_guide_lost_with_the_connection_is_read_again_once_it_is_back() {
    let mut runtime = scene("pull-guide");
    let read = "pullRequests.reviewGuide";
    let main = runtime.state.main_mut().expect("main");
    main.load_pull_guide();
    connected(&mut runtime, false);
    lose(&mut runtime, read);
    assert!(says(&runtime, NOT_CONNECTED));

    let before = count(&runtime, read);
    connected(&mut runtime, true);
    assert_eq!(count(&runtime, read), before + 1);
}

#[test]
fn a_failure_that_the_host_said_is_not_asked_again() {
    let mut runtime = scene("pulls-chosen");
    let main = runtime.state.main_mut().expect("main");
    main.open_page(Page::Pulls);
    answer_page(&mut runtime);
    let main = runtime.state.main_mut().expect("main");
    main.refresh_pull();
    heard(&mut runtime, INVALIDATE, Value::Null);
    let main = runtime.state.main_mut().expect("main");
    let refusal = Refusal {
        tag: "PullRequestOperationError".to_owned(),
        text: "The host said no.".to_owned(),
    };
    issues_scenes::answer(main, "pullRequests.detail", Err(refusal));
    settle(&mut runtime);
    let main = runtime.state.main_mut().expect("main");
    assert!(main.pull_page().is_some_and(|page| page.error.is_some()));
    asks_only_what_is_new(&mut runtime);
}
