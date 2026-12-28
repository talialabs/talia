//! An open pull request is read again by itself, at the web app's times.

use std::cell::Cell;
use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::pullwork::At;
use talia_native::app::{App, Main, Server, poll, settings};
use talia_native::{issues_scenes, pulls_scenes, scenes};
use talia_native_client::tabs::PaneFrame;
use talia_native_client::{Action, Event, News, Refusal};

use crate::drag::{drag, within};
use crate::pulls::{asked, says};
use crate::window::{actions, main_of};
use crate::{scene_timed, settle};

thread_local! {
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const DETAIL: &str = "pullRequests.detail";
const ACTIVITY: &str = "pullRequests.activity";
const CHECKS: &str = "pullRequests.checks";
const STACK: &str = "pullRequests.stack";
const INVALIDATE: &str = "pullRequests.invalidate";
const REFRESHES: &str = "pullRequests.subscribeRefreshes";
const LINKED: &str = "pullRequests.linkedThreads";
const LINK_REFRESHES: &str = "pullRequests.subscribeLinkedThreadRefreshes";

fn now() -> i64 {
    scenes::NOW + PASSED.get()
}

/// The page beside the list, read at the start.
fn open() -> Runtime<App> {
    let mut runtime = scene_timed("pulls-chosen", now);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"environment": {"capabilities": {"pullRequestChecks": true}}}));
    });
    pass(&mut runtime, 0);
    runtime
}

/// Time goes by with somebody at the app.
fn pass(runtime: &mut Runtime<App>, wait: i64) {
    runtime.state.in_use.touch(now() + wait);
    pass_unused(runtime, wait);
}

fn pass_unused(runtime: &mut Runtime<App>, wait: i64) {
    PASSED.set(PASSED.get() + wait);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// Answers the newest request of this method.
fn heard(runtime: &mut Runtime<App>, method: &str, value: Value) {
    crate::pulls::heard(runtime, method, value);
    pass_unused(runtime, 0);
}

/// How often the detail, the conversation and the checks were asked for since `before`.
fn since(runtime: &Runtime<App>, before: [usize; 3]) -> [usize; 3] {
    let all = counts(runtime);
    [0, 1, 2].map(|at| all[at] - before[at])
}

fn counts(runtime: &Runtime<App>) -> [usize; 3] {
    [DETAIL, ACTIVITY, CHECKS].map(|one| asked(runtime, one).len())
}

fn refuse(runtime: &mut Runtime<App>, method: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    let refusal = Refusal {
        tag: "PullRequestOperationError".to_owned(),
        text: "Not now.".to_owned(),
    };
    issues_scenes::answer(main, method, Err(refusal));
    pass_unused(runtime, 0);
}

fn passed() -> Value {
    json!([{"name": "build", "status": "success"}, {"name": "test", "status": "success"}])
}

/// The server says something by itself.
fn told(runtime: &mut Runtime<App>, signal: Value) {
    let (number, payload) = followed(runtime, REFRESHES).expect("followed");
    assert_eq!(payload, json!({"scoped": true}));
    streamed(runtime, number, News::Values(vec![signal]));
}

fn followed(runtime: &Runtime<App>, method: &str) -> Option<(u64, Value)> {
    { actions(runtime).iter() }.find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == method => {
            Some((*number, follow.payload.clone()))
        }
        _ => None,
    })
}

fn streamed(runtime: &mut Runtime<App>, number: u64, news: News) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Streamed { number, news });
    pass_unused(runtime, 0);
}

#[test]
fn the_page_and_its_checks_are_read_again_on_their_clocks() {
    let mut runtime = open();
    let before = counts(&runtime);
    let forgotten = asked(&runtime, INVALIDATE).len();
    pass(&mut runtime, 44 * SECOND);
    assert_eq!(since(&runtime, before), [0, 0, 0]);
    // One of its checks runs.
    pass(&mut runtime, SECOND);
    assert_eq!(since(&runtime, before), [0, 0, 1]);
    heard(
        &mut runtime,
        CHECKS,
        json!({"observedAt": now(), "state": "open", "checks": passed()}),
    );
    let page = main_of(&runtime).pull_page().expect("a page");
    let detail = page.detail.as_ref().expect("read");
    assert!(detail.checks.iter().all(|check| check.status == "success"));
    assert!(page.fresh && !page.reading);

    pass(&mut runtime, 20 * SECOND);
    assert_eq!(since(&runtime, before), [1, 0, 1]);
    assert_eq!(
        asked(&runtime, DETAIL).last().expect("asked")["allowStale"],
        false
    );
    // The server held an older one: the newer checks stay, and so does all while it is read.
    let mut older = pulls_scenes::detail();
    older["observedAt"] = json!(now() - 50 * SECOND);
    older["title"] = json!("Keep the lamp's state in two places");
    heard(&mut runtime, DETAIL, older);
    let page = main_of(&runtime).pull_page().expect("a page");
    let detail = page.detail.as_ref().expect("read");
    assert_eq!(detail.title, "Keep the lamp's state in two places");
    assert!(detail.checks.iter().all(|check| check.status == "success"));

    // With all of them over, once a minute.
    pass(&mut runtime, 39 * SECOND);
    assert_eq!(since(&runtime, before), [1, 0, 1]);
    pass(&mut runtime, SECOND);
    assert_eq!(since(&runtime, before), [1, 0, 2]);
    assert_eq!(asked(&runtime, INVALIDATE).len(), forgotten);
}

#[test]
fn a_read_that_nobody_asked_for_shows_nothing_until_it_has_something_new() {
    let mut runtime = open();
    let before = counts(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.merge_pull(now());
    let asks = |runtime: &Runtime<App>| {
        let page = main_of(runtime).pull_page().expect("a page");
        page.armed.is_some()
    };
    assert!(asks(&runtime));
    pass(&mut runtime, 2 * SECOND);
    told(&mut runtime, json!(1));
    assert_eq!(since(&runtime, before), [1, 1, 0]);
    assert!(!main_of(&runtime).pull_page().expect("a page").reading);
    // The same again: what the button asks may still be answered.
    heard(&mut runtime, DETAIL, pulls_scenes::detail());
    assert!(asks(&runtime));
    pass(&mut runtime, 65 * SECOND);
    assert!(!asks(&runtime));

    assert_eq!(since(&runtime, before)[0], 2);
    refuse(&mut runtime, DETAIL);
    refuse(&mut runtime, ACTIVITY);
    let page = main_of(&runtime).pull_page().expect("a page");
    assert!(page.error.is_none() && page.said_error.is_none() && page.fresh);
    assert!(!says(&runtime, "Not now."));
}

#[test]
fn the_conversation_is_read_again_when_the_pull_request_changed() {
    let mut runtime = open();
    let mut before = counts(&runtime);
    for (updated, reads) in [
        ("2026-12-22T10:00:00.000Z", 1),
        ("2026-12-22T10:00:00.000Z", 0),
    ] {
        pass(&mut runtime, 65 * SECOND);
        assert_eq!(since(&runtime, before)[0], 1);
        let mut detail = pulls_scenes::detail();
        detail["updatedAt"] = json!(updated);
        heard(&mut runtime, DETAIL, detail);
        assert_eq!(since(&runtime, before)[1], reads, "{updated}");
        if reads > 0 {
            heard(
                &mut runtime,
                ACTIVITY,
                json!({"comments": [], "reviewThreads": []}),
            );
        }
        before = counts(&runtime);
    }
}

#[test]
fn what_the_server_says_is_read_at_once_where_it_is_about_this_one() {
    let mut runtime = open();
    let before = counts(&runtime);
    let about = |revision: u64, number: u64| {
        json!({"revision": revision, "streamId": "a", "reason": "turn-pushed", "scope": {
            "projectId": "p1", "reference": {"projectId": "p1", "host": "github.com",
                "repository": "harbour/lighthouse", "number": number}}})
    };
    told(&mut runtime, about(1, 42));
    assert_eq!(since(&runtime, before), [0, 0, 0]);
    told(&mut runtime, about(2, 44));
    assert_eq!(since(&runtime, before), [1, 1, 0]);
    // Said again while it is on its way: read once more when that has come.
    told(&mut runtime, about(3, 44));
    assert_eq!(since(&runtime, before), [1, 1, 0]);
    heard(&mut runtime, DETAIL, pulls_scenes::detail());
    assert_eq!(since(&runtime, before)[0], 2);
    heard(&mut runtime, DETAIL, pulls_scenes::detail());

    // One that is not on the screen waits until it is.
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_page(Page::Issues);
    pass_unused(&mut runtime, 0);
    told(&mut runtime, about(4, 44));
    assert_eq!(since(&runtime, before)[0], 2);
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_page(Page::Pulls);
    pass_unused(&mut runtime, 0);
    assert_eq!(since(&runtime, before)[0], 3);
}

#[test]
fn after_a_pause_the_checks_rest_and_coming_back_reads_what_is_ten_seconds_old() {
    let mut runtime = open();
    let checks = json!({"observedAt": 1, "state": "open", "checks": passed()});
    for _ in 0..12 {
        pass_unused(&mut runtime, MINUTE);
        heard(&mut runtime, CHECKS, checks.clone());
        heard(&mut runtime, DETAIL, pulls_scenes::detail());
    }
    let before = counts(&runtime);
    pass_unused(&mut runtime, 64 * SECOND);
    assert_eq!(since(&runtime, before), [0, 0, 0]);
    pass(&mut runtime, 0);
    assert_eq!(since(&runtime, before), [1, 0, 0]);
    heard(&mut runtime, DETAIL, pulls_scenes::detail());

    // From another window, soon and later.
    for (away, reads) in [(9, 1), (10, 2)] {
        let main = runtime.state.main_mut().expect("the main screen");
        main.set_viewing(false);
        pass(&mut runtime, away * SECOND);
        let main = runtime.state.main_mut().expect("the main screen");
        main.set_viewing(true);
        pass(&mut runtime, 0);
        assert_eq!(since(&runtime, before)[0], reads, "after {away} s");
    }
}

#[test]
fn a_refresh_that_was_pressed_is_not_doubled() {
    let mut runtime = open();
    let before = counts(&runtime);
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    pass(&mut runtime, 2 * MINUTE);
    assert_eq!(
        since(&runtime, before),
        [0, 0, 0],
        "it waits for the server"
    );
    heard(&mut runtime, INVALIDATE, Value::Null);
    assert_eq!(since(&runtime, before), [1, 1, 0]);
    pass(&mut runtime, 0);
    assert_eq!(since(&runtime, before), [1, 1, 0]);
}

#[test]
fn a_page_that_is_opened_after_a_long_rest_is_not_read_twice() {
    let mut runtime = open();
    let before = counts(&runtime);
    // Nothing woke the app until somebody pressed.
    PASSED.set(PASSED.get() + 2 * MINUTE);
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    crate::pulls::heard(&mut runtime, INVALIDATE, Value::Null);
    crate::pulls::heard(&mut runtime, DETAIL, pulls_scenes::detail());
    pass(&mut runtime, 0);
    assert_eq!(since(&runtime, before), [1, 1, 0]);
}

#[test]
fn a_page_that_comes_back_after_a_failed_refresh_asks_for_its_stack() {
    let mut runtime = open();
    let mut detail = pulls_scenes::detail();
    detail["capabilities"]["stacks"] = true.into();
    detail["capabilities"]["stackActions"] = true.into();
    let refresh = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.refresh_pull();
        heard(runtime, INVALIDATE, Value::Null);
    };
    refresh(&mut runtime);
    heard(&mut runtime, DETAIL, detail.clone());
    heard(&mut runtime, STACK, Value::Null);
    refresh(&mut runtime);
    refuse(&mut runtime, DETAIL);
    let page = main_of(&runtime).pull_page().expect("a page");
    assert!(page.error.is_some());
    let stacks = asked(&runtime, STACK).len();
    // The same as before the failure.
    pass(&mut runtime, 65 * SECOND);
    heard(&mut runtime, DETAIL, detail);
    let page = main_of(&runtime).pull_page().expect("a page");
    assert!(page.error.is_none() && page.fresh);
    assert_eq!(asked(&runtime, STACK).len(), stacks + 1);
}

#[test]
fn a_conversation_that_could_not_be_read_again_is_asked_for_with_the_next_read() {
    let mut runtime = open();
    let before = counts(&runtime);
    told(&mut runtime, json!(1));
    heard(&mut runtime, DETAIL, pulls_scenes::detail());
    refuse(&mut runtime, ACTIVITY);
    pass(&mut runtime, 64 * SECOND);
    assert_eq!(since(&runtime, before)[..2], [1, 1]);
    pass(&mut runtime, SECOND);
    assert_eq!(since(&runtime, before)[..2], [2, 2]);
}

#[test]
fn a_stack_that_could_not_be_read_again_is_asked_for_with_the_next_read() {
    let mut runtime = open();
    let mut detail = pulls_scenes::detail();
    detail["capabilities"]["stacks"] = true.into();
    detail["capabilities"]["stackActions"] = true.into();
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    heard(&mut runtime, INVALIDATE, Value::Null);
    heard(&mut runtime, DETAIL, detail.clone());
    heard(&mut runtime, STACK, Value::Null);
    let stacks = asked(&runtime, STACK).len();
    told(&mut runtime, json!(1));
    assert_eq!(asked(&runtime, STACK).len(), stacks + 1);
    heard(&mut runtime, DETAIL, detail);
    refuse(&mut runtime, STACK);
    pass(&mut runtime, 64 * SECOND);
    assert_eq!(asked(&runtime, STACK).len(), stacks + 1);
    pass(&mut runtime, SECOND);
    assert_eq!(asked(&runtime, STACK).len(), stacks + 2);
}

#[test]
fn a_conversation_whose_refresh_failed_comes_back_with_the_page() {
    let mut runtime = open();
    let main = runtime.state.main_mut().expect("the main screen");
    main.refresh_pull();
    heard(&mut runtime, INVALIDATE, Value::Null);
    refuse(&mut runtime, DETAIL);
    refuse(&mut runtime, ACTIVITY);
    let page = main_of(&runtime).pull_page().expect("a page");
    assert!(page.error.is_some() && page.said_error.is_some());
    let before = counts(&runtime);
    pass(&mut runtime, 65 * SECOND);
    assert_eq!(since(&runtime, before)[..2], [1, 1]);
    heard(&mut runtime, DETAIL, pulls_scenes::detail());
    let nothing = json!({"comments": [], "reviewThreads": []});
    heard(&mut runtime, ACTIVITY, nothing);
    let page = main_of(&runtime).pull_page().expect("a page");
    assert!(page.error.is_none() && page.said_error.is_none());
}

/// A thread whose details card names a pull request, read at the start.
fn open_card() -> Runtime<App> {
    card_in(scene_timed("pull-fix", now))
}

fn card_in(mut runtime: Runtime<App>) -> Runtime<App> {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"environment": {"capabilities": {"pullRequestChecks": true}}}));
        assert!(!main.details_hidden());
    });
    pass(&mut runtime, 0);
    runtime
}

/// The thread list says that the pull request is over.
fn listed_as(runtime: &mut Runtime<App>, state: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let open = main.thread_id().map(str::to_owned);
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        for row in &mut shell.threads {
            if Some(&row.id) != open.as_ref() {
                continue;
            }
            for link in Arc::make_mut(&mut Arc::make_mut(row).pulls) {
                if let Some(snapshot) = &mut link.snapshot {
                    snapshot.state = state.to_owned();
                }
            }
        }
        main.show_at_once(view);
    });
    pass(runtime, 0);
}

#[test]
fn the_details_card_is_read_again_every_ten_minutes_and_its_checks_each_minute() {
    let mut runtime = open_card();
    let before = counts(&runtime);
    let forgotten = asked(&runtime, INVALIDATE).len();
    pass(&mut runtime, 59 * SECOND);
    assert_eq!(since(&runtime, before), [0, 0, 0]);
    pass(&mut runtime, SECOND);
    assert_eq!(since(&runtime, before), [0, 0, 1]);
    pass(&mut runtime, 8 * MINUTE);
    assert_eq!(since(&runtime, before)[0], 0);
    pass(&mut runtime, MINUTE);
    assert_eq!(since(&runtime, before)[..2], [1, 0]);
    assert_eq!(asked(&runtime, INVALIDATE).len(), forgotten);
}

#[test]
fn what_the_thread_list_says_has_the_card_read_again_and_the_server_forgets_nothing() {
    let mut runtime = open_card();
    let before = counts(&runtime);
    let forgotten = asked(&runtime, INVALIDATE).len();
    listed_as(&mut runtime, "merged");
    // The server would only say what it said just now.
    assert_eq!(since(&runtime, before)[0], 0);
    pass(&mut runtime, 65 * SECOND);
    assert_eq!(since(&runtime, before)[0], 1);
    let page = main_of(&runtime).pullwork_detail(At::Card);
    let mut merged = page.is_some().then(pulls_scenes::detail).expect("read");
    merged["number"] = json!(52);
    merged["state"] = json!("merged");
    heard(&mut runtime, DETAIL, merged);
    let read = main_of(&runtime).pullwork_detail(At::Card).expect("read");
    assert_eq!(read.state, "merged");
    // It is over: nothing is asked for it any more.
    pass(&mut runtime, 30 * MINUTE);
    assert_eq!(since(&runtime, before)[0], 1);
    assert_eq!(asked(&runtime, INVALIDATE).len(), forgotten);
}

/// Whether the card is read by `change` and in the minutes after it, with somebody at the app.
fn goes_on(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Runtime<App>)) -> bool {
    let before = counts(runtime);
    change(runtime);
    settle(runtime);
    pass(runtime, 11 * MINUTE);
    let read = since(runtime, before);
    if read == [0, 0, 0] {
        return false;
    }
    assert_eq!(read[0], 1, "{read:?}");
    heard(runtime, DETAIL, card_detail());
    true
}

/// What the server says of the card's pull request.
fn card_detail() -> Value {
    let mut detail = pulls_scenes::detail();
    detail["number"] = json!(52);
    detail["state"] = json!("open");
    detail
}

type Change = fn(&mut Main);

#[test]
fn a_details_card_that_is_not_drawn_asks_for_nothing() {
    let on = |change: Change| {
        move |runtime: &mut Runtime<App>| {
            runtime.update(move |app, _| change(app.main_mut().expect("the main screen")));
        }
    };
    let ways: [(&str, Change, Change); 3] = [
        (
            "put away",
            |main| main.hide_details(true),
            |main| main.hide_details(false),
        ),
        (
            "without the row",
            |main| main.show_on_card("branch", false),
            |main| main.show_on_card("branch", true),
        ),
        (
            "under the settings",
            |main| main.open_settings(settings::Page::Home),
            Main::close_settings,
        ),
    ];
    for (name, away, back) in ways {
        let mut runtime = open_card();
        assert!(goes_on(&mut runtime, |_| {}), "{name}: before");
        assert!(!goes_on(&mut runtime, on(away)), "{name}: away");
        assert!(goes_on(&mut runtime, on(back)), "{name}: back");
    }
}

#[test]
fn in_a_narrow_window_the_details_card_is_read_while_it_is_open_over_it() {
    let mut runtime = card_in(crate::scene_in("pull-fix", (1100.0, 800.0), now));
    assert!(!goes_on(&mut runtime, |_| {}));
    let press = |runtime: &mut Runtime<App>| {
        runtime.click("details-toggle");
    };
    assert!(goes_on(&mut runtime, press));
    crate::double_press::wait(&mut runtime, 2.0);
    assert!(!goes_on(&mut runtime, press));
}

#[test]
fn a_details_card_rests_with_nobody_there_and_is_read_when_somebody_comes_back() {
    let mut runtime = open_card();
    for _ in 0..6 {
        pass_unused(&mut runtime, MINUTE);
    }
    let before = counts(&runtime);
    for _ in 0..20 {
        pass_unused(&mut runtime, MINUTE);
    }
    assert_eq!(since(&runtime, before), [0, 0, 0]);
    pass(&mut runtime, 0);
    assert_eq!(since(&runtime, before)[0], 1);
}

#[test]
fn what_the_thread_list_says_is_read_twice_and_again_after_a_failure() {
    let mut runtime = open_card();
    pass(&mut runtime, 2 * MINUTE);
    let before = counts(&runtime);
    listed_as(&mut runtime, "closed");
    assert_eq!(since(&runtime, before)[0], 1);
    // The server still had the older answer.
    heard(&mut runtime, DETAIL, card_detail());
    pass(&mut runtime, 64 * SECOND);
    assert_eq!(since(&runtime, before)[0], 1);
    pass(&mut runtime, SECOND);
    assert_eq!(since(&runtime, before)[0], 2);
    refuse(&mut runtime, DETAIL);
    pass(&mut runtime, 65 * SECOND);
    assert_eq!(since(&runtime, before)[0], 3);
    heard(&mut runtime, DETAIL, card_detail());
    pass(&mut runtime, 5 * MINUTE);
    assert_eq!(since(&runtime, before)[0], 3);
}

/// Which of the two servers, "Desk" and "Tower", are asked for their card's pull request by
/// `change` and in the minutes after it, with somebody at the app.
fn cards_read(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Runtime<App>)) -> [bool; 2] {
    let asked = |runtime: &Runtime<App>| {
        ["env-desk", "env-tower"].map(|id| {
            let main = runtime.state.machines.parked(id);
            let main = main.unwrap_or_else(|| main_of(runtime));
            let Server::Scripted(actions) = &main.server else {
                panic!("a scripted server");
            };
            let is_it =
                |one: &&Action| matches!(one, Action::Call { call, .. } if call.method == DETAIL);
            actions.iter().filter(is_it).count()
        })
    };
    let before = asked(runtime);
    change(runtime);
    settle(runtime);
    // What was asked for on coming into sight, and then on the card's clock: one that is on its
    // way is not asked for again.
    heard(runtime, DETAIL, card_detail());
    pass(runtime, 11 * MINUTE);
    heard(runtime, DETAIL, card_detail());
    let after = asked(runtime);
    [0, 1].map(|at| after[at] > before[at])
}

/// Where a server's pane is on the window, whose panes are those of all of them.
fn pane_of(main: &Main) -> PaneFrame {
    let pane = main.pane_ref(main.keyboard_pane()).expect("a pane");
    let is_it = |one: &PaneFrame| one.pane == pane.place();
    main.pane_frames().into_iter().find(is_it).expect("drawn")
}

#[test]
fn of_two_servers_in_one_column_the_card_of_the_one_with_the_keyboard_is_read() {
    let mut runtime = scene_timed("pull-fix-two-servers", now);
    pass(&mut runtime, 0);
    // Side by side the card has no place beside them.
    assert_eq!(cards_read(&mut runtime, |_| {}), [false, false]);
    let desk = pane_of(main_of(&runtime)).frame;
    let tower = runtime.state.machines.parked("env-tower").expect("beside");
    let tab = pane_of(tower).tabs[0].1;
    let (from, to) = (within(tab, 0.6, 0.5), within(desk, 0.5, 0.9));
    let read = cards_read(&mut runtime, |runtime| drag(runtime, from, to));
    assert_eq!(main_of(&runtime).environment, "Tower", "it was moved");
    assert_eq!(read, [false, true]);
    let desk = runtime.state.machines.parked("env-desk").expect("above");
    let [desk, tower] = [desk, main_of(&runtime)].map(|main| pane_of(main).frame);
    assert!((desk.left - tower.left).abs() < 1.0, "one column");
    assert!(desk.bottom <= tower.top + 1.0, "one over the other");
    for (id, name, expected) in [
        ("env-desk", "Desk", [true, false]),
        ("env-tower", "Tower", [false, true]),
    ] {
        let there = runtime.state.machines.parked(id).expect("in the column");
        let pane = there.keyboard_pane();
        let read = cards_read(&mut runtime, |runtime| {
            runtime.update(|app, tx| app.keyboard_in(pane, tx));
        });
        assert_eq!(main_of(&runtime).environment, name);
        assert_eq!(read, expected, "{name}");
    }
}

#[test]
fn beside_another_pane_the_details_card_is_read_while_it_is_open_over_them() {
    let mut runtime = open_card();
    assert!(goes_on(&mut runtime, |_| {}));
    let split = |runtime: &mut Runtime<App>| crate::split::tab_menu(runtime, "Split right");
    assert!(!goes_on(&mut runtime, split));
    assert_eq!(main_of(&runtime).panes().len(), 2);
    let press = |runtime: &mut Runtime<App>| {
        runtime.click("details-toggle");
    };
    assert!(goes_on(&mut runtime, press));
    crate::double_press::wait(&mut runtime, 2.0);
    assert!(!goes_on(&mut runtime, press));
}

/// The page of a pull request that two threads are linked from.
fn with_linked(can: &Value) -> Runtime<App> {
    let mut runtime = scene_timed("pull-head", now);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"environment": {"capabilities": can}}));
    });
    pass(&mut runtime, 0);
    assert!(says(&runtime, "Linked from 2 threads"));
    runtime
}

#[test]
fn the_linked_threads_are_read_when_the_server_says_that_links_changed() {
    let mut runtime = with_linked(&json!({"linkedThreadRefreshes": true}));
    let (number, payload) = followed(&runtime, LINK_REFRESHES).expect("followed");
    assert_eq!(payload, json!({}));
    let linked = |runtime: &Runtime<App>| asked(runtime, LINKED).len();
    let (first, before) = (linked(&runtime), counts(&runtime));
    let changed = |revision: u64| News::Values(vec![revision.into()]);
    streamed(&mut runtime, number, changed(1));
    assert_eq!(linked(&runtime), first + 1);
    heard(&mut runtime, LINKED, json!({"threads": []}));
    assert!(!says(&runtime, "Linked from 2 threads"));
    // One that is not on the screen is read when it comes back there.
    let on = |runtime: &mut Runtime<App>, change: Change| {
        runtime.update(move |app, _| change(app.main_mut().expect("the main screen")));
        pass_unused(runtime, 0);
    };
    on(&mut runtime, |main| {
        main.open_settings(settings::Page::Home)
    });
    streamed(&mut runtime, number, changed(2));
    streamed(&mut runtime, number, changed(3));
    assert_eq!(linked(&runtime), first + 1);
    on(&mut runtime, Main::close_settings);
    assert_eq!(linked(&runtime), first + 2);
    // What was said without a connection was missed.
    streamed(&mut runtime, number, News::Again);
    assert_eq!(linked(&runtime), first + 3);
    pass_unused(&mut runtime, SECOND);
    assert_eq!(linked(&runtime), first + 3);
    // Its host was asked for nothing.
    assert_eq!(since(&runtime, before), [0, 0, 0]);
}

#[test]
fn an_older_server_is_not_asked_to_say_that_links_changed() {
    let runtime = with_linked(&json!({}));
    assert!(followed(&runtime, REFRESHES).is_some());
    assert!(followed(&runtime, LINK_REFRESHES).is_none());
}
