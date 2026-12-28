//! Linked issues are read again while they are on the screen, and every place that shows one says
//! the same.

use std::cell::Cell;
use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, poll};
use talia_native::{icons, scenes};
use talia_native_client::issues::Link;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::{Action, Event, NOT_REACHED, News, Refusal};

use crate::window::{actions, main_of};
use crate::{scene, scene_timed, settle};

thread_local! {
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;

/// Three issues of one repository in two rows, the first one's thread open. The server can what
/// `can` names.
fn rows(can: &[&str]) -> Runtime<App> {
    let mut runtime = scene_timed("marks", || scenes::NOW + PASSED.get());
    say(&mut runtime, can);
    runtime
}

/// What the server can, which comes with every new connection.
fn say(runtime: &mut Runtime<App>, can: &[&str]) {
    let can: serde_json::Map<String, Value> = { can.iter() }
        .map(|name| ((*name).to_owned(), json!(true)))
        .collect();
    change(runtime, |main| {
        main.set_config(&json!({"environment": {"capabilities": can}}));
    });
    pass(runtime, 0);
}

fn change(runtime: &mut Runtime<App>, what: impl FnOnce(&mut Main)) {
    what(runtime.state.main_mut().expect("the main screen"));
    settle(runtime);
}

/// Time goes by with somebody at the app.
fn pass(runtime: &mut Runtime<App>, wait: i64) {
    runtime
        .state
        .in_use
        .touch(scenes::NOW + PASSED.get() + wait);
    pass_unused(runtime, wait);
}

/// The same without a key or the pointer.
fn pass_unused(runtime: &mut Runtime<App>, wait: i64) {
    PASSED.set(PASSED.get() + wait);
    runtime.update(|app, tx| {
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// The questions of this kind so far, each with its number.
fn asked(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    { actions(runtime).iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == method => {
                Some((*number, call.payload.clone()))
            }
            _ => None,
        })
        .collect()
}

fn count(runtime: &Runtime<App>, method: &str) -> usize {
    asked(runtime, method).len()
}

/// Answers the last question of this kind.
fn answer(runtime: &mut Runtime<App>, method: &str, answer: Result<Value, Refusal>) {
    let (number, _) = asked(runtime, method).pop().expect("asked");
    change(runtime, |main| {
        main.heard(Event::Answered { number, answer });
    });
}

fn keys(asked: &Value) -> Vec<&str> {
    let keys = asked["keys"].as_array().into_iter().flatten();
    keys.filter_map(Value::as_str).collect()
}

/// What a tracker says of issues, each with whether it is open and the minute it was changed.
fn said(issues: &[(u64, bool, u32)]) -> Value {
    let one = |&(number, open, minute): &(u64, bool, u32)| {
        let state = if open {
            json!({"category": "open", "name": "Open"})
        } else {
            json!({"category": "closed", "name": "Completed", "closeReason": "completed"})
        };
        json!({
            "tracker": "github", "host": "github.com", "scope": "keeper/lamp",
            "key": number.to_string(), "displayKey": format!("#{number}"),
            "title": "The lamp flickers", "url": "https://github.com/keeper/lamp/issues/7",
            "author": null, "state": state, "createdAt": "2026-12-21T09:00:00.000Z",
            "updatedAt": format!("2026-12-21T10:{minute:02}:00.000Z"), "closedAt": null,
            "assignees": [], "labels": [], "commentCount": 0,
        })
    };
    issues.iter().map(one).collect()
}

fn category(runtime: &Runtime<App>, number: u64) -> Option<String> {
    let id = format!("github github.com keeper/lamp {number}");
    main_of(runtime)
        .issue_state(&id)
        .map(|state| state.category.clone())
}

fn refusal(tag: &str, text: &str) -> Refusal {
    Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    }
}

const TOGETHER: &str = "issues.summaries";
const ALONE: &str = "issues.detail";

#[test]
fn issues_in_sight_are_read_in_one_request_each_minute_while_one_is_open() {
    for (can, tracker) in [
        ("gitHubIssueSummaries", "github"),
        ("gitLabIssueSummaries", "gitlab"),
    ] {
        PASSED.set(0);
        let mut runtime = scene_timed("marks", || scenes::NOW + PASSED.get());
        change(&mut runtime, |main| {
            for row in &mut Arc::make_mut(&mut main.view.shell).threads {
                for link in Arc::make_mut(&mut Arc::make_mut(row).issues) {
                    link.tracker = tracker.to_owned();
                }
            }
        });
        assert_eq!(count(&runtime, ALONE), 0, "the server has not said yet");
        say(&mut runtime, &[can]);
        let first = asked(&runtime, TOGETHER);
        assert_eq!(first.len(), 1, "{tracker}: {first:?}");
        assert_eq!(keys(&first[0].1), ["7", "8", "9"]);
        assert_eq!(first[0].1["scope"], "keeper/lamp");
        assert_eq!(first[0].1["key"], Value::Null);
        assert_eq!(count(&runtime, ALONE), 0, "{tracker}");
    }
    let mut runtime = rows(&["gitHubIssueSummaries"]);
    let read = count(&runtime, TOGETHER);
    let open = said(&[(7, true, 1), (8, false, 1), (9, false, 1)]);
    answer(&mut runtime, TOGETHER, Ok(open));
    assert_eq!(category(&runtime, 7).as_deref(), Some("open"));
    pass(&mut runtime, MINUTE - SECOND);
    assert_eq!(count(&runtime, TOGETHER), read);
    pass(&mut runtime, SECOND);
    assert_eq!(count(&runtime, TOGETHER), read + 1);
    // The closed ones go along: it is one request all the same.
    let last = asked(&runtime, TOGETHER).pop().expect("asked").1;
    assert_eq!(keys(&last), ["7", "8", "9"]);
    // While it is on its way the last word stays, and nothing more is asked.
    assert_eq!(category(&runtime, 7).as_deref(), Some("open"));
    pass(&mut runtime, 5 * MINUTE);
    assert_eq!(count(&runtime, TOGETHER), read + 1);
    let closed = said(&[(7, false, 2), (8, false, 1), (9, false, 1)]);
    answer(&mut runtime, TOGETHER, Ok(closed));
    assert_eq!(category(&runtime, 7).as_deref(), Some("closed"));
    // All closed: every ten minutes, as one can be opened again.
    pass(&mut runtime, 4 * MINUTE);
    assert_eq!(count(&runtime, TOGETHER), read + 1);
    pass(&mut runtime, MINUTE);
    assert_eq!(count(&runtime, TOGETHER), read + 2);
}

#[test]
fn an_older_answer_does_not_replace_a_newer_one() {
    let mut runtime = rows(&["gitHubIssueSummaries"]);
    answer(&mut runtime, TOGETHER, Ok(said(&[(7, false, 9)])));
    pass(&mut runtime, 10 * MINUTE);
    answer(&mut runtime, TOGETHER, Ok(said(&[(7, true, 3)])));
    assert_eq!(category(&runtime, 7).as_deref(), Some("closed"));
}

/// A server that reads them one at a time is asked as the web app asks it: no clock.
#[test]
fn one_by_one_they_are_read_when_they_come_on_the_screen_and_are_old() {
    let mut runtime = rows(&[]);
    assert_eq!(count(&runtime, ALONE), 3);
    let numbers = asked(&runtime, ALONE);
    change(&mut runtime, |main| {
        for (number, payload) in &numbers {
            let key = payload["key"].as_str().and_then(|key| key.parse().ok());
            let answer = Ok(said(&[(key.expect("a number"), true, 1)])[0].take());
            main.heard(Event::Answered {
                number: *number,
                answer,
            });
        }
    });
    assert_eq!(category(&runtime, 8).as_deref(), Some("open"));
    pass(&mut runtime, 20 * MINUTE);
    assert_eq!(count(&runtime, ALONE), 3, "they stayed on the screen");
    let now = scenes::NOW + PASSED.get();
    let main = runtime.state.main_mut().expect("the main screen");
    // The window is hidden and comes back.
    assert_eq!(main.issue_watch_tick(now, false), None);
    main.issue_watch_tick(now + SECOND, true);
    assert_eq!(count(&runtime, ALONE), 6);
}

#[test]
fn what_is_younger_than_half_a_minute_is_not_read_again_on_coming_back() {
    let mut runtime = rows(&["gitHubIssueSummaries"]);
    answer(
        &mut runtime,
        TOGETHER,
        Ok(said(&[(7, true, 1), (8, true, 1), (9, true, 1)])),
    );
    let now = scenes::NOW + PASSED.get();
    let main = runtime.state.main_mut().expect("the main screen");
    main.issue_watch_tick(now + 28 * SECOND, false);
    main.issue_watch_tick(now + 29 * SECOND, true);
    assert_eq!(count(&runtime, TOGETHER), 1);
    let main = runtime.state.main_mut().expect("the main screen");
    // Nothing is asked while it is hidden, however long.
    main.issue_watch_tick(now + 31 * SECOND, false);
    main.issue_watch_tick(now + 10 * MINUTE, false);
    assert_eq!(count(&runtime, TOGETHER), 1);
    let main = runtime.state.main_mut().expect("the main screen");
    main.issue_watch_tick(now + 10 * MINUTE, true);
    assert_eq!(count(&runtime, TOGETHER), 2);
}

#[test]
fn after_six_minutes_without_a_key_nothing_is_asked_until_the_next_one() {
    let mut runtime = rows(&["gitHubIssueSummaries"]);
    let open = || Ok(said(&[(7, true, 1), (8, true, 1), (9, true, 1)]));
    answer(&mut runtime, TOGETHER, open());
    pass(&mut runtime, 0);
    for minute in 1..6 {
        pass_unused(&mut runtime, MINUTE);
        assert_eq!(count(&runtime, TOGETHER), 1 + minute);
        answer(&mut runtime, TOGETHER, open());
    }
    for _ in 0..30 {
        pass_unused(&mut runtime, MINUTE);
    }
    assert_eq!(count(&runtime, TOGETHER), 6);
    assert_eq!(category(&runtime, 7).as_deref(), Some("open"));
    // Somebody is back: at once, and then each minute again.
    pass(&mut runtime, 0);
    assert_eq!(count(&runtime, TOGETHER), 7);
    answer(&mut runtime, TOGETHER, open());
    pass(&mut runtime, MINUTE);
    assert_eq!(count(&runtime, TOGETHER), 8);
}

#[test]
fn a_tracker_that_refuses_for_too_many_requests_is_left_alone_until_it_says() {
    let mut runtime = rows(&["gitHubIssueSummaries"]);
    let until = scenes::NOW + 20 * MINUTE;
    let limited = json!({"reason": "rate-limited", "retryAt": until, "operation": "summaries",
        "detail": "GitHub API rate limit exceeded."});
    let limited = refusal("IssueOperationError", &limited.to_string());
    answer(&mut runtime, TOGETHER, Err(limited));
    pass(&mut runtime, 20 * MINUTE - SECOND);
    assert_eq!(count(&runtime, TOGETHER), 1);
    pass(&mut runtime, SECOND);
    assert_eq!(count(&runtime, TOGETHER), 2);
}

#[test]
fn after_other_failures_the_wait_grows_and_the_last_state_stays() {
    let mut runtime = rows(&["gitHubIssueSummaries"]);
    let open = said(&[(7, true, 1), (8, true, 1), (9, true, 1)]);
    answer(&mut runtime, TOGETHER, Ok(open));
    pass(&mut runtime, MINUTE);
    for wait in [1, 2, 4, 8, 10, 10] {
        let before = count(&runtime, TOGETHER);
        answer(&mut runtime, TOGETHER, Err(refusal("", "Not now.")));
        assert_eq!(category(&runtime, 7).as_deref(), Some("open"));
        pass(&mut runtime, wait * MINUTE - SECOND);
        assert_eq!(count(&runtime, TOGETHER), before, "{wait}");
        pass(&mut runtime, SECOND);
        assert_eq!(count(&runtime, TOGETHER), before + 1, "{wait}");
    }
}

#[test]
fn a_question_that_got_no_answer_is_asked_again_on_a_new_connection_once() {
    let mut runtime = rows(&[]);
    let first = count(&runtime, ALONE);
    let lost = || Err(refusal(NOT_REACHED, "The connection broke."));
    answer(&mut runtime, ALONE, lost());
    pass(&mut runtime, MINUTE - SECOND);
    assert_eq!(count(&runtime, ALONE), first);
    // The configuration comes with it, and is the same.
    say(&mut runtime, &[]);
    assert_eq!(count(&runtime, ALONE), first + 1);
    say(&mut runtime, &[]);
    assert_eq!(count(&runtime, ALONE), first + 1);
    // Too late for an answer, and the connection goes on: after the wait.
    answer(&mut runtime, ALONE, lost());
    pass(&mut runtime, 2 * MINUTE - SECOND);
    assert_eq!(count(&runtime, ALONE), first + 1);
    pass(&mut runtime, SECOND);
    assert_eq!(count(&runtime, ALONE), first + 2);
}

#[test]
fn one_read_alone_that_failed_is_asked_again_after_the_wait() {
    let mut runtime = rows(&[]);
    let first = count(&runtime, ALONE);
    for wait in [1, 2] {
        let before = count(&runtime, ALONE);
        answer(&mut runtime, ALONE, Err(refusal("", "Not now.")));
        pass(&mut runtime, wait * MINUTE - SECOND);
        assert_eq!(count(&runtime, ALONE), before, "{wait}");
        pass(&mut runtime, SECOND);
        assert_eq!(count(&runtime, ALONE), before + 1, "{wait}");
    }
    assert_eq!(count(&runtime, ALONE), first + 2);
}

/// The open thread's details card reads its issue whole, which can fail where the state alone can
/// still be had.
#[test]
fn a_whole_read_that_failed_does_not_hold_up_the_state() {
    let mut runtime = scene_timed("issue-beside", || scenes::NOW + PASSED.get());
    say(&mut runtime, &["gitHubIssueSummaries"]);
    let id = "github github.com harbour/lighthouse 41";
    change(&mut runtime, |main| main.load_issue(id, true));
    let (whole, states) = (count(&runtime, ALONE), count(&runtime, TOGETHER));
    pass(&mut runtime, MINUTE);
    assert_eq!(count(&runtime, TOGETHER), states, "one read at a time");
    answer(&mut runtime, ALONE, Err(refusal("", "Not now.")));
    pass(&mut runtime, 0);
    assert_eq!(count(&runtime, TOGETHER), states + 1);
    // Changed no later than what the page has.
    let mut closed = said(&[(41, false, 0)]);
    closed[0]["updatedAt"] = json!("2026-12-21T09:30:00.000Z");
    answer(&mut runtime, TOGETHER, Ok(closed));
    let state = main_of(&runtime).issue_state(id);
    assert_eq!(state.expect("said").category, "closed");
    pass(&mut runtime, SECOND);
    assert_eq!(count(&runtime, TOGETHER), states + 1);
    assert_eq!(count(&runtime, ALONE), whole, "nor is it read whole again");
}

#[test]
fn one_that_the_tracker_does_not_know_is_asked_for_as_seldom_as_a_closed_one() {
    let mut runtime = rows(&["gitHubIssueSummaries"]);
    let read = count(&runtime, TOGETHER);
    let known = said(&[(7, false, 1), (8, false, 1)]);
    answer(&mut runtime, TOGETHER, Ok(known));
    pass(&mut runtime, 5 * MINUTE);
    pass(&mut runtime, 5 * MINUTE - SECOND);
    assert_eq!(count(&runtime, TOGETHER), read);
    pass(&mut runtime, SECOND);
    assert_eq!(count(&runtime, TOGETHER), read + 1);
}

#[test]
fn only_rows_in_sight_are_read_and_others_when_they_are_scrolled_to() {
    // A scene whose server has not said yet what it can: nothing is read before the end of the way.
    let mut runtime = scene_timed("marks", || scenes::NOW + PASSED.get());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let like = shell.threads[0].clone();
        for at in 0..60 {
            let id = format!("linked-{at:02}");
            let mut row = ThreadRow::sample(&id, &id, &like.project, ThreadState::Idle, like.at);
            row.project_id.clone_from(&like.project_id);
            row.section = Section::Active;
            let link = json!({
                "tracker": "github", "host": "github.com", "scope": "keeper/lamp",
                "key": (100 + at).to_string(), "projectId": like.project_id,
                "displayKey": format!("#{}", 100 + at), "title": "The lamp flickers",
                "url": "https://github.com/keeper/lamp/issues/100",
                "linkedAt": "2026-12-21T10:00:00Z",
            });
            let link: Link = serde_json::from_value(link).expect("a link");
            row.issues = Arc::new(vec![link]);
            shell.threads.push(Arc::new(row));
        }
        main.show_at_once(view);
    });
    settle(&mut runtime);
    // It starts at the open thread, which can be further down.
    runtime.wheel(100.0, 400.0, 9000.0);
    settle(&mut runtime);
    say(&mut runtime, &["gitHubIssueSummaries"]);
    let read = |runtime: &Runtime<App>| -> usize {
        { asked(runtime, TOGETHER).into_iter() }
            .map(|(_, one)| keys(&one).len())
            .sum()
    };
    let first = read(&runtime);
    assert!((3..30).contains(&first), "{first}");
    pass(&mut runtime, SECOND);
    assert_eq!(read(&runtime), first);
    runtime.wheel(100.0, 400.0, -900.0);
    settle(&mut runtime);
    pass(&mut runtime, SECOND);
    let more = read(&runtime);
    assert!(more > first && more < 60, "{first}, then {more}");
}

/// The signs in the tab strip, by the number of the issue.
fn tab_sign(runtime: &Runtime<App>, number: u64) -> Option<&'static str> {
    let main = main_of(runtime);
    let pane = main.panes().into_iter().find_map(|pane| {
        main.with_pane(pane, |main| {
            let tabs = &main.tab_pane()?.tabs;
            let tab = tabs.iter().find(|tab| {
                main.held_of(tab).is_some_and(|held| {
                    matches!(held.surface, Surface::Issue { ref key, .. } if *key == format!("#{number}"))
                })
            })?;
            Some(format!("thread-tab:{}", tab.id))
        })
        .flatten()
    });
    let tab = pane.expect("its tab");
    let elements = runtime.elements();
    let inside = |path: &str| path.split('/').any(|part| part == tab);
    [
        &icons::CIRCLE_DOT,
        &icons::CIRCLE_CHECK,
        &icons::CIRCLE_SLASH,
    ]
    .into_iter()
    .map(|icon| icon.name)
    .find(|name| {
        { elements.iter() }.any(|one| one.key.as_deref() == Some(name) && inside(&one.path))
    })
}

#[test]
fn the_tab_of_a_closed_issue_has_the_sign_of_the_list() {
    let runtime = scene("issue-tabs");
    assert_eq!(tab_sign(&runtime, 41), Some(icons::CIRCLE_DOT.name));
    assert_eq!(tab_sign(&runtime, 38), Some(icons::CIRCLE_CHECK.name));
    assert_eq!(tab_sign(&runtime, 33), Some(icons::CIRCLE_CHECK.name));
}

#[test]
fn an_open_page_is_read_whole_again_once_when_its_issue_changed() {
    let mut runtime = scene_timed("issue-beside", || scenes::NOW + PASSED.get());
    say(&mut runtime, &["gitHubIssueSummaries"]);
    let whole = count(&runtime, ALONE);
    pass(&mut runtime, MINUTE);
    assert_eq!(count(&runtime, TOGETHER), 1);
    let mut closed = said(&[(41, false, 0)]);
    closed[0]["updatedAt"] = json!("2026-12-22T10:00:00.000Z");
    answer(&mut runtime, TOGETHER, Ok(closed));
    pass(&mut runtime, SECOND);
    let reads = asked(&runtime, ALONE);
    assert_eq!(reads.len(), whole + 1);
    assert_eq!(reads.last().expect("asked").1["refresh"], true);
    // It says so before its text is here, on its page and on its tab.
    let id = "github github.com harbour/lighthouse 41";
    let main = main_of(&runtime);
    let detail = main.issues.opened(id).and_then(|one| one.detail.as_ref());
    assert_eq!(detail.expect("read").entry.state.category, "closed");
    assert_eq!(tab_sign(&runtime, 41), Some(icons::CIRCLE_CHECK.name));
    // A read that nobody asked for says nothing when it fails.
    answer(&mut runtime, ALONE, Err(refusal("", "Not now.")));
    let main = main_of(&runtime);
    assert!(
        main.issues
            .opened(id)
            .is_some_and(|one| one.error.is_none())
    );
    pass(&mut runtime, SECOND);
    assert_eq!(count(&runtime, ALONE), whole + 1);
}

#[test]
fn the_threads_of_an_open_issue_are_read_when_the_server_says_that_links_changed() {
    let mut runtime = scene_timed("issue-beside", || scenes::NOW + PASSED.get());
    let linked = "issues.linkedThreads";
    say(&mut runtime, &["gitHubIssueSummaries"]);
    let follows = |runtime: &Runtime<App>| {
        { actions(runtime).iter() }.find_map(|action| match action {
            Action::Follow { number, follow }
                if follow.method == "pullRequests.subscribeLinkedThreadRefreshes" =>
            {
                Some(*number)
            }
            _ => None,
        })
    };
    // An older server cannot say it.
    assert_eq!(follows(&runtime), None);
    say(
        &mut runtime,
        &["gitHubIssueSummaries", "linkedThreadRefreshes"],
    );
    let number = follows(&runtime).expect("followed");
    // Also while nobody is there: our own server knows it.
    pass_unused(&mut runtime, 20 * MINUTE);
    let before = [linked, ALONE, TOGETHER].map(|one| count(&runtime, one));
    for revision in [1, 2] {
        change(&mut runtime, |main| {
            main.heard(Event::Streamed {
                number,
                news: News::Values(vec![json!(revision)]),
            });
        });
        pass_unused(&mut runtime, 0);
    }
    let after = [linked, ALONE, TOGETHER].map(|one| count(&runtime, one));
    assert_eq!(after, [before[0] + 2, before[1], before[2]]);
    // An answer to the first that comes last says nothing.
    let asked = asked(&runtime, linked);
    let [.., (first, _), (second, _)] = &asked[..] else {
        panic!("asked twice");
    };
    let thread = json!({"id": "t2", "projectId": "p1", "title": "Lamp", "archivedAt": null});
    for (number, threads) in [(*second, json!([thread])), (*first, json!([]))] {
        change(&mut runtime, |main| {
            main.heard(Event::Answered {
                number,
                answer: Ok(json!({"threads": threads})),
            });
        });
    }
    let id = "github github.com harbour/lighthouse 41";
    let opened = main_of(&runtime).issues.opened(id).expect("open");
    let threads = opened.threads.as_ref().expect("read");
    assert_eq!(threads.len(), 1);
}
