//! The lists of pull requests and of issues are read again by themselves, at the web app's times.

use std::cell::Cell;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::{App, Main, poll, settings};
use talia_native::{issues_scenes, pulls_scenes, scenes};
use talia_native_client::{Action, Event, News, Refusal};

use crate::pulls::{asked, press, row, says};
use crate::window::{actions, main_of};
use crate::{scene_timed, settle};

thread_local! {
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const PULLS: &str = "pullRequests.list";
const ISSUES: &str = "issues.list";
const HOST: &str = "github.com";

fn now() -> i64 {
    scenes::NOW + PASSED.get()
}

fn open(scene: &str) -> Runtime<App> {
    let mut runtime = scene_timed(scene, now);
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

fn change(runtime: &mut Runtime<App>, what: impl FnOnce(&mut Main)) {
    what(runtime.state.main_mut().expect("the main screen"));
    pass_unused(runtime, 0);
}

fn count(runtime: &Runtime<App>, method: &str) -> usize {
    asked(runtime, method).len()
}

/// Answers every question about the pull requests after the first `known`.
fn answer_pulls(runtime: &mut Runtime<App>, known: usize, answer: &Result<Value, Refusal>) {
    let numbers = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == PULLS => Some(*number),
        _ => None,
    });
    let numbers: Vec<u64> = numbers.skip(known).collect();
    change(runtime, |main| {
        for number in numbers {
            main.heard(Event::Answered {
                number,
                answer: answer.clone(),
            });
        }
    });
}

fn refusal() -> Refusal {
    Refusal {
        tag: "PullRequestOperationError".to_owned(),
        text: "Not now.".to_owned(),
    }
}

/// The server says something by itself.
fn told(runtime: &mut Runtime<App>, signal: Value) {
    let followed = { actions(runtime).iter() }.find_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "pullRequests.subscribeRefreshes" => {
            Some(*number)
        }
        _ => None,
    });
    let number = followed.expect("followed");
    change(runtime, |main| {
        main.heard(Event::Streamed {
            number,
            news: News::Values(vec![signal]),
        });
    });
}

#[test]
fn the_pull_requests_are_read_again_every_five_minutes_and_nothing_says_so() {
    let mut runtime = open("pulls");
    let before = count(&runtime, PULLS);
    pass(&mut runtime, 5 * MINUTE - SECOND);
    assert_eq!(count(&runtime, PULLS), before);
    pass(&mut runtime, SECOND);
    // The list, one's own and those one is asked to review.
    assert_eq!(count(&runtime, PULLS), before + 3);
    assert_eq!(count(&runtime, "pullRequests.invalidate"), 0);
    assert!(!main_of(&runtime).pulls.loading());
    // One read at a time.
    pass(&mut runtime, 6 * MINUTE);
    assert_eq!(count(&runtime, PULLS), before + 3);

    let rows = main_of(&runtime).pulls.groups();
    answer_pulls(&mut runtime, before, &Err(refusal()));
    assert!(main_of(&runtime).pulls.error().is_none() && !says(&runtime, "Not now."));
    assert_eq!(main_of(&runtime).pulls.groups(), rows);

    // It was asked for six minutes ago.
    assert_eq!(count(&runtime, PULLS), before + 6);
    change(&mut runtime, pulls_scenes::answer);
    assert_eq!(count(&runtime, PULLS), before + 6);
    assert_eq!(main_of(&runtime).pulls.groups(), rows);

    pass(&mut runtime, 5 * MINUTE);
    let mut changed = pulls_scenes::listing("all");
    changed["entries"][0]["title"] = json!("Keep the lamp lit in two places");
    answer_pulls(&mut runtime, before + 6, &Ok(changed));
    let groups = main_of(&runtime).pulls.groups();
    let mut rows = groups.iter().flat_map(|group| &group.entries);
    assert!(rows.any(|row| row.title == "Keep the lamp lit in two places"));
}

#[test]
fn a_list_rests_while_nobody_is_there_and_is_read_on_coming_back() {
    let mut runtime = open("pulls");
    let before = count(&runtime, PULLS);
    for _ in 0..12 {
        pass_unused(&mut runtime, MINUTE);
        change(&mut runtime, pulls_scenes::answer);
    }
    assert_eq!(count(&runtime, PULLS), before + 3, "once, before the pause");
    pass(&mut runtime, 0);
    assert_eq!(count(&runtime, PULLS), before + 6);
    change(&mut runtime, pulls_scenes::answer);

    // From another window, soon and later.
    for (away, reads) in [(9, 6), (1, 9)] {
        change(&mut runtime, |main| main.set_viewing(false));
        pass(&mut runtime, away * SECOND);
        change(&mut runtime, |main| main.set_viewing(true));
        assert_eq!(
            count(&runtime, PULLS),
            before + reads,
            "after {away} s more"
        );
    }
}

#[test]
fn a_list_under_the_settings_waits_until_they_are_closed() {
    for (scene, method) in [("pulls", PULLS), ("issues", ISSUES)] {
        for (time, read) in [
            (29 * SECOND, false),
            (30 * SECOND, true),
            (11 * MINUTE, true),
        ] {
            let mut runtime = open(scene);
            let before = count(&runtime, method);
            change(&mut runtime, |main| {
                main.open_settings(settings::Page::Home)
            });
            pass(&mut runtime, time);
            assert_eq!(count(&runtime, method), before, "{method}, {time}");
            change(&mut runtime, Main::close_settings);
            pass(&mut runtime, 0);
            let more = count(&runtime, method) > before;
            assert_eq!(more, read, "{method}, {time}");
        }
    }
}

#[test]
fn a_list_is_read_when_the_server_says_that_it_changed() {
    let mut runtime = open("pulls");
    let before = count(&runtime, PULLS);
    let signal = |revision: u64, reason: &str| {
        json!({"revision": revision, "streamId": "a", "reason": reason,
            "scope": {"projectId": "p1"}})
    };
    // Nothing was pushed.
    told(&mut runtime, signal(1, "turn"));
    assert_eq!(count(&runtime, PULLS), before);
    told(&mut runtime, signal(2, "turn-pushed"));
    assert_eq!(count(&runtime, PULLS), before + 3);
    // Said again while they are on their way: once more after them.
    told(&mut runtime, signal(3, "turn-pushed"));
    assert_eq!(count(&runtime, PULLS), before + 3);
    change(&mut runtime, pulls_scenes::answer);
    assert_eq!(count(&runtime, PULLS), before + 6);
    change(&mut runtime, pulls_scenes::answer);
    assert_eq!(count(&runtime, PULLS), before + 6);

    // A list that is not on the screen waits, and is read once when it comes there.
    change(&mut runtime, |main| main.open_page(Page::Issues));
    told(&mut runtime, signal(4, "turn-pushed"));
    assert_eq!(count(&runtime, PULLS), before + 6);
    change(&mut runtime, |main| main.open_page(Page::Pulls));
    assert_eq!(count(&runtime, PULLS), before + 9);
}

/// The list with a second page under the first and a third to go on to, and both as one answer.
fn two_pages() -> (Runtime<App>, Value) {
    let mut runtime = open("pulls");
    let mut first = pulls_scenes::listing("all");
    first["nextCursors"] = json!({"github.com Harbour/Lighthouse": "two"});
    change(&mut runtime, |main| main.open_page(Page::Issues));
    let known = count(&runtime, PULLS);
    change(&mut runtime, |main| main.open_page(Page::Pulls));
    answer_pulls(&mut runtime, known, &Ok(first));
    press(&mut runtime, "pull-more");
    let mut both = pulls_scenes::listing("all");
    both["nextCursors"] = json!({"github.com Harbour/Lighthouse": "three"});
    let mut second = both.clone();
    second["entries"].as_array_mut().expect("rows").truncate(1);
    second["entries"][0]["number"] = json!(12);
    second["entries"][0]["url"] = json!("https://github.com/Harbour/Lighthouse/pull/12");
    let last = second["entries"][0].clone();
    both["entries"].as_array_mut().expect("rows").push(last);
    let known = count(&runtime, PULLS) - 1;
    answer_pulls(&mut runtime, known, &Ok(second));
    (runtime, both)
}

#[test]
fn load_more_is_there_again_after_a_page_that_failed() {
    let (mut runtime, both) = two_pages();
    let known = count(&runtime, PULLS);
    press(&mut runtime, "pull-more");
    answer_pulls(&mut runtime, known, &Err(refusal()));
    assert!(main_of(&runtime).pulls.error().is_some());
    assert!(runtime.find("pull-more").is_none());

    // The list is what it was, and goes on from where it did.
    let known = count(&runtime, PULLS);
    pass(&mut runtime, 5 * MINUTE);
    answer_pulls(&mut runtime, known, &Ok(both));
    assert!(main_of(&runtime).pulls.error().is_none());
    let known = count(&runtime, PULLS);
    press(&mut runtime, "pull-more");
    let sent = asked(&runtime, PULLS).split_off(known);
    assert_eq!(
        sent[0]["cursors"],
        json!({"github.com Harbour/Lighthouse": "three"})
    );
}

#[test]
fn the_pages_of_load_more_stay_until_the_longer_one_is_there() {
    let (mut runtime, _) = two_pages();
    let there = |runtime: &Runtime<App>| {
        for key in [row(44), row(12), "pull-more".to_owned()] {
            assert!(runtime.find(&key).is_some(), "no {key}");
        }
    };
    there(&runtime);

    let known = count(&runtime, PULLS);
    pass(&mut runtime, 5 * MINUTE);
    let sent = asked(&runtime, PULLS).split_off(known);
    assert!(sent.iter().all(|one| one["cursors"].is_null()));
    assert!(sent.iter().any(|one| one["limit"] == 198), "{sent:?}");
    there(&runtime);
    answer_pulls(&mut runtime, known, &Err(refusal()));
    there(&runtime);
    assert!(main_of(&runtime).pulls.error().is_none());

    let known = count(&runtime, PULLS);
    pass(&mut runtime, 5 * MINUTE);
    let mut longer = pulls_scenes::listing("all");
    longer["entries"][0]["title"] = json!("Keep the lamp lit in two places");
    answer_pulls(&mut runtime, known, &Ok(longer));
    assert!(says(&runtime, "Keep the lamp lit in two places"));
    assert!(runtime.find(&row(12)).is_none());
}

#[test]
fn a_row_goes_on_asking_when_the_list_is_what_it_was() {
    let mut runtime = open("pulls-ready");
    let known = count(&runtime, PULLS);
    pass(&mut runtime, 5 * MINUTE);
    let merge = "pull-need:github.com:Harbour/Lighthouse#42";
    press(&mut runtime, merge);
    assert!(says(&runtime, "Confirm merge #42?"));
    change(&mut runtime, pulls_scenes::answer_ready);
    assert_eq!(count(&runtime, PULLS), known + 3);
    assert!(says(&runtime, "Confirm merge #42?"));

    // Another list may say something else of that row.
    pass(&mut runtime, 5 * MINUTE);
    // For the pointer too, or this press belongs to the one before.
    crate::double_press::wait(&mut runtime, 2.0);
    press(&mut runtime, merge);
    assert!(says(&runtime, "Confirm merge #42?"));
    let mut changed = pulls_scenes::ready_listing("all");
    changed["entries"][0]["title"] = json!("Keep the lamp lit in two places");
    answer_pulls(&mut runtime, known + 3, &Ok(changed));
    assert!(!says(&runtime, "Confirm merge #42?"));
}

fn issue(number: u64, title: &str) -> Value {
    json!({"projectId": "p1", "projectTitle": "Lighthouse", "tracker": "github", "host": HOST,
        "scope": "Harbour/Lighthouse", "key": number.to_string(),
        "displayKey": format!("#{number}"), "title": title,
        "state": {"category": "open", "name": "Open"}})
}

/// One page of issues, with another after it or not.
fn issue_page(rows: &[(u64, &str)], next: Option<&str>) -> Value {
    let rows = rows.iter().map(|(number, title)| issue(*number, title));
    let mut page = issues_scenes::listing(rows.collect());
    page["nextCursors"] = next.map_or_else(
        || json!({}),
        |next| json!({"github.com Harbour/Lighthouse": next}),
    );
    page
}

fn answer_issues(runtime: &mut Runtime<App>, page: Value) {
    change(runtime, |main| {
        issues_scenes::answer(main, ISSUES, Ok(page));
    });
}

fn titles(runtime: &Runtime<App>) -> Vec<String> {
    let listing = main_of(runtime).issues.listing().expect("a list");
    listing
        .entries
        .iter()
        .map(|row| row.title.clone())
        .collect()
}

#[test]
fn the_issues_are_read_again_as_far_down_as_they_were() {
    let mut runtime = open("issues");
    change(&mut runtime, |main| main.load_issues(false));
    answer_issues(&mut runtime, issue_page(&[(41, "Lamp")], Some("two")));
    change(&mut runtime, |main| main.more_issues(HOST));
    answer_issues(&mut runtime, issue_page(&[(12, "Buoy")], Some("three")));
    let before = count(&runtime, ISSUES);
    pass(&mut runtime, 5 * MINUTE - SECOND);
    assert_eq!(count(&runtime, ISSUES), before);
    pass(&mut runtime, SECOND);
    assert_eq!(count(&runtime, ISSUES), before + 1);
    let last = |runtime: &Runtime<App>| asked(runtime, ISSUES).pop().expect("asked");
    assert!(last(&runtime)["cursors"].is_null() && last(&runtime)["refresh"].is_null());

    // Nothing is shorter until the second page is there again as well.
    answer_issues(
        &mut runtime,
        issue_page(&[(41, "Lamp again")], Some("two b")),
    );
    assert_eq!(titles(&runtime), ["Lamp", "Buoy"]);
    assert_eq!(
        last(&runtime)["cursors"],
        json!({"github.com Harbour/Lighthouse": "two b"})
    );
    answer_issues(
        &mut runtime,
        issue_page(&[(12, "Buoy again")], Some("three b")),
    );
    assert_eq!(titles(&runtime), ["Lamp again", "Buoy again"]);
    assert_eq!(count(&runtime, ISSUES), before + 2);

    // One that fails leaves all as it is.
    pass(&mut runtime, 5 * MINUTE);
    let refused = Refusal {
        tag: "IssueOperationError".to_owned(),
        text: r#"{"_tag":"IssueOperationError","operation":"list","detail":"Not now."}"#.to_owned(),
    };
    change(&mut runtime, |main| {
        issues_scenes::answer(main, ISSUES, Err(refused));
    });
    assert_eq!(titles(&runtime), ["Lamp again", "Buoy again"]);
    assert!(main_of(&runtime).issues.error().is_none());
}

#[test]
fn load_more_does_not_wait_for_a_read_that_nobody_asked_for() {
    let mut runtime = open("issues");
    change(&mut runtime, |main| main.load_issues(false));
    answer_issues(&mut runtime, issue_page(&[(41, "Lamp")], Some("two")));
    let before = count(&runtime, ISSUES);
    pass(&mut runtime, 5 * MINUTE);
    assert_eq!(count(&runtime, ISSUES), before + 1);
    change(&mut runtime, |main| main.more_issues(HOST));
    assert_eq!(count(&runtime, ISSUES), before + 2);
    answer_issues(&mut runtime, issue_page(&[(12, "Buoy")], None));
    assert_eq!(titles(&runtime), ["Lamp", "Buoy"]);
}
