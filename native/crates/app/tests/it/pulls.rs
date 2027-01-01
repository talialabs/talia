//! The page of all pull requests.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering::SeqCst};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::{App, Screen, poll};
use talia_native::{SIZE, host_with, issues_scenes, pulls_scenes, scenes};
use talia_native_client::thread_pulls::Link;
use talia_native_client::workflows::Pull;
use talia_native_client::{Action, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::issues::{GitHub, scripted_gh};
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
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
    // What needs this person is first: their own to fix, their own to merge, then what waits for
    // their review; the others are after it.
    assert!(says(&runtime, "Needs you 3") && says(&runtime, "Others 2"));
    assert!(gone(&runtime, "Authored"));
    for (above, below) in [(40, 42), (42, 44), (44, 37)] {
        assert!(height_of(&runtime, &row(above)) < height_of(&runtime, &row(below)));
    }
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
    // Deleting it asks first, by its name.
    press(&mut runtime, "saved-views");
    press(&mut runtime, "view-delete");
    assert_eq!(main_of(&runtime).pulls.views.list().len(), 1);
    assert!(says(&runtime, "Delete view “PRs Requesting My Review”?"));
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "view-delete-yes");
    assert!(main_of(&runtime).pulls.views.list().is_empty());
}

#[test]
fn a_question_about_a_view_goes_with_its_page() {
    let mut runtime = scene("issues-view-delete");
    assert!(runtime.find("view-delete-question").is_some());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("main");
        main.open_settings(talia_native::app::settings::Page::Home);
    });
    settle(&mut runtime);
    assert!(runtime.find("view-delete-question").is_none());
    runtime.update(|app, _| app.main_mut().expect("main").close_settings());
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).page(), Some(Page::Issues));
    assert!(runtime.find("view-delete-question").is_none());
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

/// Whether nothing of this name is shown.
fn gone(runtime: &Runtime<App>, words: &str) -> bool {
    !says(runtime, words)
}

#[test]
fn a_row_says_where_its_pull_request_stands() {
    let mut runtime = scene("pulls");
    for words in [
        "Waiting on your review",
        "Ready to merge into main, Checks: All checks have passed",
        "Checks are failing, Checks: Some checks were not successful",
        "Conflicts with main",
    ] {
        assert!(says(&runtime, words), "{words}");
    }
    // The first that is so is said, and no other.
    assert!(gone(&runtime, "Changes requested") && gone(&runtime, "Checks running"));
    // One that is alone here keeps the mark of its stack.
    assert!(says(&runtime, "Stack 7, layer 1 of 3"));

    let checks = "pull-checks-of:github.com:Harbour/Lighthouse#40";
    press(&mut runtime, checks);
    assert!(says(&runtime, "Loading checks…"));
    // The row itself was not pressed.
    assert!(runtime.find("pull-page").is_none());
    let sent = asked(&runtime, "pullRequests.detail");
    let sent = sent.last().expect("the checks were asked for");
    assert_eq!(
        (&sent["number"], &sent["allowStale"]),
        (&json!(40), &json!(false))
    );
    let check = |name: &str, status: &str| {
        json!({"name": name, "status": status, "description": null,
            "url": "https://ci.example/1"})
    };
    let checked = json!({"checks": [check("build", "success"), check("tides", "failure")]});
    heard(&mut runtime, "pullRequests.detail", checked);
    assert!(says(&runtime, "tides, Failed") && gone(&runtime, "build, Passed"));
    press(&mut runtime, "pull-checks-all");
    assert!(height_of(&runtime, "pull-check:0") < height_of(&runtime, "pull-check:1"));
    assert!(says(&runtime, "build, Passed") && says(&runtime, "Details of tides"));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("pull-menu").is_none());
}

#[test]
fn the_mark_of_a_stack_opens_its_layers_and_a_layer_its_page() {
    let mut runtime = scene("pulls");
    let mark = "pull-stack:github.com:Harbour/Lighthouse#42";
    press(&mut runtime, mark);
    assert!(says(&runtime, "Loading stack…"));
    heard(&mut runtime, "pullRequests.stack", pulls_scenes::layers());
    // The top one is first.
    let (top, bottom) = ("pull-layer:45", "pull-layer:42");
    assert!(height_of(&runtime, top) < height_of(&runtime, bottom));
    assert!(says(&runtime, "Stop the horn when it clears, Draft"));

    // Asked again, the last answer stays, and a refusal is said beside it.
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(runtime.find("pull-menu").is_none());
    press(&mut runtime, mark);
    assert!(runtime.find(top).is_some());
    assert!(says(&runtime, "Refreshing…"));
    let main = runtime.state.main_mut().expect("the main screen");
    let refused = Refusal {
        tag: String::new(),
        text: "no answer".to_owned(),
    };
    issues_scenes::answer(main, "pullRequests.stack", Err(refused));
    settle(&mut runtime);
    assert!(says(&runtime, "May be stale"));
    press(&mut runtime, "pull-layers-retry");
    heard(&mut runtime, "pullRequests.stack", pulls_scenes::layers());
    assert!(gone(&runtime, "May be stale"));

    press(&mut runtime, "pull-layer:43");
    assert!(runtime.find("pull-menu").is_none());
    let chosen = main_of(&runtime).pulls.chosen().map(|one| one.number);
    assert_eq!(chosen, Some(43));
}

#[test]
fn the_layers_of_a_stack_are_one_row_until_it_is_unfolded() {
    const STACK: &str = "github.com:Harbour/Lighthouse#stack9";
    let mut runtime = scene("pulls-stack");
    assert!(runtime.find(&row(35)).is_none() && runtime.find(&row(37)).is_none());
    assert!(says(&runtime, "Stack of 2 pull requests from #35"));
    // It speaks for the layer that holds it up.
    assert!(says(&runtime, "#37: Conflicts with main"));

    let fold = format!("pull-fold:{STACK}");
    press(&mut runtime, &fold);
    // The bottom one is first, and neither says again what the rows round it say.
    assert!(height_of(&runtime, &row(35)) < height_of(&runtime, &row(37)));
    assert!(gone(&runtime, "Stack 9, layer"));
    press(&mut runtime, &row(35));
    let chosen = main_of(&runtime).pulls.chosen().map(|one| one.number);
    assert_eq!(chosen, Some(35));
    press(&mut runtime, &fold);
    assert!(runtime.find(&row(35)).is_none());

    // One opened from elsewhere shows where it is.
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_chosen_pull();
    main.show_pull_page(Pull {
        project: "p1".to_owned(),
        host: Some("github.com".to_owned()),
        repository: "Harbour/Lighthouse".to_owned(),
        number: 37,
    });
    settle(&mut runtime);
    assert!(runtime.find(&row(37)).is_some());
}

#[test]
fn a_stack_kept_on_a_threads_link_is_shown_until_its_host_answers() {
    let mut runtime = scene("pulls");
    let layer = |number: u64| json!({"number": number, "headBranch": format!("work/{number}"), "state": "open"});
    let link = json!({"host": "github.com", "repository": "harbour/lighthouse", "number": 42,
        "url": "https://github.com/Harbour/Lighthouse/pull/42", "source": "agent",
        "linkedAt": "2026-12-01T08:00:00.000Z", "snapshot": null,
        "stack": {"kind": "native", "id": "7", "number": 7, "url": "https://example.com/7",
            "base": "main", "layers": [layer(42), layer(43)]}});
    let link: Link = serde_json::from_value(link).expect("a link");
    let main = runtime.state.main_mut().expect("the main screen");
    let mut shell = (*main.view.shell).clone();
    let thread = shell.threads.last_mut().expect("a thread");
    Arc::make_mut(thread).pulls = Arc::new(vec![link]);
    main.view.shell = Arc::new(shell);
    let mark = "pull-stack:github.com:Harbour/Lighthouse#42";
    press(&mut runtime, mark);
    assert!(says(&runtime, "Refreshing…") && gone(&runtime, "Loading stack…"));
    assert!(runtime.find("pull-layer:43").is_some());
    assert!(gone(&runtime, "Synced"), "no host answered yet");

    // One that its host refuses stays, and one that its host no longer has goes.
    let main = runtime.state.main_mut().expect("the main screen");
    let refused = Refusal {
        tag: String::new(),
        text: "no answer".to_owned(),
    };
    issues_scenes::answer(main, "pullRequests.stack", Err(refused));
    settle(&mut runtime);
    assert!(says(&runtime, "May be stale") && runtime.find("pull-layer:43").is_some());
    press(&mut runtime, "pull-layers-retry");
    heard(&mut runtime, "pullRequests.stack", Value::Null);
    assert!(says(&runtime, "no longer in a stack"));
}

thread_local! {
    static RESTED: Cell<i64> = const { Cell::new(0) };
}

/// The pointer goes there and stays for a while.
fn rest_on(runtime: &mut Runtime<App>, (x, y): (f32, f32), wait: i64) {
    runtime.pointer_move(x, y);
    settle(runtime);
    RESTED.set(RESTED.get() + wait);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

#[test]
fn a_size_says_what_was_changed_while_the_pointer_rests_on_it() {
    let sizes = |number: u64| format!("pull-size:github.com:Harbour/Lighthouse#{number}");
    let mut runtime = scene_timed("pulls-stack", || scenes::NOW + RESTED.get());
    let method = "pullRequests.changeBreakdown";
    let place = runtime.find(&sizes(42)).expect("a size");
    rest_on(&mut runtime, place, 599);
    assert_eq!(asked(&runtime, method)[0]["number"], 42);
    assert!(gone(&runtime, "Loading breakdown"));
    rest_on(&mut runtime, place, 1);
    assert!(says(&runtime, "Loading breakdown"));
    heard(&mut runtime, method, pulls_scenes::breakdown(1_518, 30));
    assert!(says(&runtime, "Code 1,012 additions, 30 deletions"));
    assert!(says(&runtime, "Tests 506 additions, 0 deletions"));
    assert!(says(&runtime, "Total 118 additions, 30 deletions"));
    assert!(gone(&runtime, "Mocks"));
    rest_on(&mut runtime, (1.0, 1.0), 100);
    assert!(gone(&runtime, "Total 118"));
    // Not asked for again so soon.
    rest_on(&mut runtime, place, 600);
    assert!(says(&runtime, "Total 118"));
    assert_eq!(asked(&runtime, method).len(), 1);

    // A folded stack tells its layers apart, and asks for them when its card opens.
    let folded = "pull-size-stack:github.com:Harbour/Lighthouse#stack9";
    let place = runtime.find(folded).expect("the size of a stack");
    rest_on(&mut runtime, (1.0, 1.0), 100);
    rest_on(&mut runtime, (1.0, 1.0), 400);
    rest_on(&mut runtime, place, 599);
    assert_eq!(asked(&runtime, method).len(), 1);
    rest_on(&mut runtime, place, 1);
    assert_eq!(asked(&runtime, method).len(), 3);
    pulls_scenes::answer_breakdowns(runtime.state.main_mut().expect("the main screen"));
    settle(&mut runtime);
    assert!(says(&runtime, "Code 4 additions, 1 deletions"));
    assert!(says(&runtime, "Code 42 additions, 12 deletions"));
    assert!(gone(&runtime, "Total "));

    // A press there is one on the row.
    press(&mut runtime, &sizes(42));
    let chosen = main_of(&runtime).pulls.chosen().map(|one| one.number);
    assert_eq!(chosen, Some(42));
    assert!(gone(&runtime, "Code 4"));
}

/// The card of a size lies over the button of its row, and keeps presses, until the pointer has left.
#[test]
fn a_row_s_button_works_once_the_card_of_its_size_is_gone() {
    let mut runtime = scene_timed("pulls-size", || scenes::NOW + RESTED.get());
    let button = "pull-need:github.com:Harbour/Lighthouse#42";
    let chosen = |runtime: &Runtime<App>| {
        let chosen = main_of(runtime).pulls.chosen();
        chosen.map(|one| one.number)
    };
    assert!(says(&runtime, "Total 118 additions"));
    press(&mut runtime, button);
    assert_eq!(chosen(&runtime), None);
    rest_on(&mut runtime, (1.0, 1.0), 100);
    assert!(gone(&runtime, "Total 118"));
    press(&mut runtime, button);
    assert_eq!(chosen(&runtime), Some(42));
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
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "pull-merge");
    assert!(says(&runtime, QUESTION));
    let main = runtime.state.main_mut().expect("the main screen");
    main.back_from_page();
    main.open_page(Page::Pulls);
    settle(&mut runtime);
    assert!(!says(&runtime, QUESTION));

    // Confirmed, it is this one that is merged, and the list is read again.
    wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "pull-merge");
    PASSED.store(800, SeqCst);
    wait_out_a_double_click(&mut runtime);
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
