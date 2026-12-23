//! The page of all pull requests.

use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with, issues_scenes, pulls_scenes, scenes};
use talia_native_client::{Action, Store};
use talia_native_testing::{Home, Server};

use crate::issues::{GitHub, scripted_gh};
use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, scene_timed, settle};

/// What was sent with each request of this method, the oldest first.
pub(crate) fn asked(runtime: &Runtime<App>, method: &str) -> Vec<Value> {
    let calls = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == method => Some(call.payload.clone()),
        _ => None,
    });
    calls.collect()
}

fn last(runtime: &Runtime<App>) -> Value {
    let list = asked(runtime, "pullRequests.list");
    list.last().cloned().expect("a list was asked for")
}

/// Answers the newest request of this method.
pub(crate) fn heard(runtime: &mut Runtime<App>, method: &str, value: Value) {
    let main = runtime.state.main_mut().expect("the main screen");
    issues_scenes::answer(main, method, Ok(value));
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>) {
    pulls_scenes::answer(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
}

pub(crate) fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

pub(crate) fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut names = runtime.elements().into_iter();
    names.any(|one| one.accessible_name.is_some_and(|name| name.contains(words)))
}

pub(crate) fn row(number: u64) -> String {
    format!("pull:github.com:Harbour/Lighthouse#{number}")
}

/// How far down the window it is.
fn height_of(runtime: &Runtime<App>, key: &str) -> f32 {
    runtime.find(key).unwrap_or_else(|| panic!("no {key}")).1
}

#[test]
fn the_sidebar_opens_the_list_under_its_headings() {
    let mut runtime = scene("light");
    press(&mut runtime, "open-pulls");
    assert_eq!(main_of(&runtime).page(), Some(Page::Pulls));
    assert_eq!(
        last(&runtime),
        json!({"state": "open", "involvement": "all", "limit": 99})
    );
    assert!(says(&runtime, "Loading pull requests…"));
    answer(&mut runtime);
    let involved: Vec<Value> = asked(&runtime, "pullRequests.list")
        .iter()
        .map(|sent| sent["involvement"].clone())
        .collect();
    assert_eq!(involved, ["all", "authored", "reviewing"]);
    // The ones this person wrote are first, then what waits for their review, then the others.
    assert!(height_of(&runtime, &row(40)) < height_of(&runtime, &row(44)));
    assert!(height_of(&runtime, &row(44)) < height_of(&runtime, &row(37)));
    assert!(says(
        &runtime,
        "Pull request #40: Count leap years in the tide tables, Draft"
    ));
}

#[test]
fn the_menus_narrow_what_is_asked_and_the_order_does_not() {
    let mut runtime = scene("pulls");
    press(&mut runtime, "pull-filters");
    // The menu reads the list of every state for what it offers.
    assert_eq!(last(&runtime)["state"], "all");
    answer(&mut runtime);

    press(&mut runtime, "pulls-labels");
    press(&mut runtime, "pull-label:bug");
    assert_eq!(last(&runtime)["filters"], json!({"labels": [["bug"]]}));
    answer(&mut runtime);
    press(&mut runtime, "pulls-draft");
    press(&mut runtime, "pull-draft:Hide drafts");
    let filters = json!({"draft": "hide", "labels": [["bug"]]});
    assert_eq!(last(&runtime)["filters"], filters);
    answer(&mut runtime);
    press(&mut runtime, "pulls-state");
    press(&mut runtime, "pull-state:Closed");
    let sent = asked(&runtime, "pullRequests.list");
    assert!(sent.contains(
        &json!({"state": "closed", "involvement": "all", "limit": 99,
        "filters": {"draft": "hide", "labels": [["bug"]]}})
    ));
    answer(&mut runtime);

    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("pull-menu").is_none());

    let before = asked(&runtime, "pullRequests.list").len();
    press(&mut runtime, "pull-sort");
    press(&mut runtime, "pull-sort:Largest shown");
    assert!(runtime.find("pull-menu").is_none());
    assert_eq!(asked(&runtime, "pullRequests.list").len(), before);
}

#[test]
fn a_typed_qualifier_goes_to_the_server_as_a_filter() {
    let mut runtime = scene("pulls");
    press(&mut runtime, "pull-search");
    enter(&mut runtime, "label:bug lamp");
    settle(&mut runtime);
    let sent = last(&runtime);
    assert_eq!(sent["query"], "lamp", "{sent}");
    assert_eq!(sent["filters"], json!({"labels": [["bug"]]}), "{sent}");
    answer(&mut runtime);
    assert!(runtime.find(&row(44)).is_some());
    assert!(runtime.find(&row(42)).is_none());
}

#[test]
fn a_saved_view_brings_its_filter_back() {
    let mut runtime = scene("pulls");
    press(&mut runtime, "pull-filters");
    press(&mut runtime, "pulls-involvement");
    press(&mut runtime, "pull-involvement:Reviewing");
    answer(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    let filter = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        main.pulls.filter().involvement
    };
    let reviewing = filter(&runtime);
    press(&mut runtime, "saved-views");
    press(&mut runtime, "view-save");
    // The name it suggests for this filter.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    press(&mut runtime, "pull-filters");
    press(&mut runtime, "pulls-involvement");
    press(&mut runtime, "pull-involvement:All");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert_ne!(filter(&runtime), reviewing);
    press(&mut runtime, "saved-views");
    press(&mut runtime, "view:PRs Requesting My Review");
    assert_eq!(filter(&runtime), reviewing);
}

#[test]
fn the_next_page_is_asked_from_where_the_last_ended_and_put_after_it() {
    let mut runtime = scene("light");
    press(&mut runtime, "open-pulls");
    let mut first = pulls_scenes::listing("all");
    first["nextCursors"] = json!({"github.com Harbour/Lighthouse": "after-35"});
    first["truncated"] = json!(true);
    heard(&mut runtime, "pullRequests.list", first.clone());
    answer(&mut runtime);
    press(&mut runtime, "pull-more");
    let sent = last(&runtime);
    assert_eq!(
        sent["cursors"],
        json!({"github.com Harbour/Lighthouse": "after-35"})
    );
    let mut next = pulls_scenes::listing("all");
    next["entries"].as_array_mut().expect("rows").truncate(1);
    next["entries"][0]["number"] = json!(12);
    next["entries"][0]["url"] = json!("https://github.com/Harbour/Lighthouse/pull/12");
    heard(&mut runtime, "pullRequests.list", next);
    assert!(
        runtime.find(&row(44)).is_some(),
        "{:?}",
        runtime.find(&row(44))
    );
    assert!(runtime.find(&row(12)).is_some());
    assert!(runtime.find("pull-more").is_none());
}

static PASSED: AtomicI64 = AtomicI64::new(0);

const QUESTION: &str = "Merge with 1 of 2 running?";

#[test]
fn a_merge_beside_the_list_is_of_the_chosen_one_and_its_question_ends_with_it() {
    let mut runtime = scene_timed("pulls-chosen", || scenes::NOW + PASSED.load(SeqCst));
    let groups = main_of(&runtime).pulls.groups();
    let rows: Vec<_> = { groups.iter() }
        .flat_map(|group| group.entries.iter().cloned())
        .collect();
    let of = |number: u64| rows.iter().find(|one| one.number == number).expect("a row");

    // Another one is chosen, and then this one again.
    press(&mut runtime, "pull-merge");
    assert!(says(&runtime, QUESTION));
    let main = runtime.state.main_mut().expect("the main screen");
    main.select_pull(of(42));
    main.select_pull(of(44));
    settle(&mut runtime);
    assert!(!says(&runtime, QUESTION));

    // The page is left and come back to.
    press(&mut runtime, "pull-merge");
    assert!(says(&runtime, QUESTION));
    let main = runtime.state.main_mut().expect("the main screen");
    main.back_from_page();
    main.open_page(Page::Pulls);
    settle(&mut runtime);
    assert!(!says(&runtime, QUESTION));

    // Confirmed, it is this one that is merged, and the list is read again.
    press(&mut runtime, "pull-merge");
    PASSED.store(500, SeqCst);
    press(&mut runtime, "pull-merge");
    heard(&mut runtime, "pullRequests.invalidate", Value::Null);
    heard(&mut runtime, "pullRequests.detail", pulls_scenes::detail());
    let merge = asked(&runtime, "pullRequests.runAction");
    let merge = merge.last().expect("the merge");
    assert_eq!(merge["number"], 44, "{merge}");
    assert_eq!(merge["projectId"], "p1", "{merge}");
    heard(&mut runtime, "pullRequests.runAction", Value::Null);
    assert!(asked(&runtime, "pullRequests.invalidate").contains(&json!({})));

    // The one opened beside it has a tab of its own, and stands there next.
    press(&mut runtime, "pulls-close");
    assert_eq!(
        main_of(&runtime).pulls.chosen().map(|one| one.number),
        Some(42)
    );
    press(&mut runtime, "pulls-close");
    assert!(runtime.find("pull-page").is_none());
}

/// The recorded answers of the server's own list tests.
fn github_says(name: &str, _: &[(String, Value)]) -> Option<Value> {
    const RECORDED: &str = include_str!("../upstream/pulls.json");
    let recorded: Value = serde_json::from_str(RECORDED).expect("the recorded answers");
    recorded.get(name).cloned()
}

#[test]
fn the_list_is_read_and_narrowed_on_a_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let github: GitHub = scripted_gh(&home, github_says);
    let (server, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(
        &mut runtime,
        "opening the thread",
        |runtime| matches!(&runtime.state.screen, Screen::Main(main) if main.thread().is_some()),
    );

    let shows = |key: &'static str| move |runtime: &Runtime<App>| runtime.find(key).is_some();
    let nine = "pull:github.com:Acme/App#9";
    until(&mut runtime, "the entry", shows("open-pulls"));
    runtime.click("open-pulls");
    until(&mut runtime, "the list", shows(nine));
    runtime.click(nine);
    until(&mut runtime, "its page", shows("pull-page"));
    runtime.click("pulls-close");
    runtime.frame(FRAME);
    let searched = |words: &'static str| {
        let github = &github;
        move |_: &Runtime<App>| {
            let sent = github.sent("PullRequestSearchWithStacks");
            sent.is_some_and(|sent| sent["variables"]["q"].to_string().contains(words))
        }
    };
    assert!(searched("repo:Acme/App")(&runtime));

    runtime.click("pull-filters");
    until(&mut runtime, "the filters", shows("pulls-state"));
    runtime.click("pulls-state");
    until(&mut runtime, "the states", shows("pull-state:Closed"));
    runtime.click("pull-state:Closed");
    until(&mut runtime, "the closed ones", searched("is:closed"));
    runtime.key(KeyEvent::from(Key::Escape));
    until(&mut runtime, "the menu gone", |runtime| {
        runtime.find("pull-menu").is_none()
    });

    runtime.click("pull-search");
    enter(&mut runtime, "label:bug");
    until(&mut runtime, "the label's search", searched("label:"));
    drop(runtime);
    tokio.block_on(server.kill());
}
