//! The times until a limit is reset go down while they are on the screen.

use std::sync::atomic::{AtomicI64, Ordering::SeqCst};
use std::time::Duration;

use rune::{NetworkKind, NetworkStatus, Runtime};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native::scenes;
use talia_native_client::connection::State as Connection;
use talia_native_client::usage::pools::REFRESH;
use talia_native_client::usage::{Provider, iso};
use talia_native_client::{Action, NOT_REACHED, Refusal};

use crate::settle;
use crate::usage_credit::{answer, answer_reads, reported, scene_timed, sent, set_up, tower};
use crate::window::main_of;

const MINUTE: i64 = 60_000;

/// The times of resets among the words inside the element with `key`.
fn times(runtime: &Runtime<App>, key: &str) -> Vec<String> {
    let all = runtime.elements();
    let holder = { all.iter() }.find(|one| one.key.as_deref() == Some(key));
    let inside = format!("{}/", holder.unwrap_or_else(|| panic!("no {key}")).path);
    { all.iter() }
        .filter(|one| one.path.starts_with(&inside))
        .filter_map(|one| one.text.clone())
        .filter(|words| words.starts_with('↻') || words.to_lowercase().starts_with("resets"))
        .collect()
}

fn card_of_codex(runtime: &Runtime<App>) -> String {
    let all = runtime.elements().into_iter();
    let mut keys = all.filter_map(|one| one.key);
    keys.find(|key| key.starts_with("usage-card-codex-"))
        .expect("the row of a window of Codex")
}

/// What was asked of `main` because of a reset: fresh limits, and nothing else.
fn asked(main: &Main) -> usize {
    let Server::Scripted(actions) = &main.server else {
        panic!("a scripted server");
    };
    let is_wanted = |payload: &Value| {
        payload["limitsOnly"] == true && payload["fresh"] == true && payload["cwd"].is_null()
    };
    { actions.iter() }
        .filter(|one| {
            matches!(one, Action::Call { call, .. }
                if call.method == REFRESH && is_wanted(&call.payload))
        })
        .count()
}

fn next(runtime: &mut Runtime<App>, seen: bool) -> Option<Duration> {
    let now = runtime.state.time();
    runtime.state.count_limits_down(now, seen).1
}

#[test]
fn the_times_on_the_usage_page_go_down_each_minute_while_it_is_seen() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    let card = card_of_codex(&runtime);
    assert_eq!(times(&runtime, &card), ["↻ 1h 36m"]);
    PASSED.store(20_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(times(&runtime, &card), ["↻ 1h 36m"]);
    assert_eq!(next(&mut runtime, true), Some(Duration::from_secs(40)));
    assert_eq!(next(&mut runtime, false), None, "nobody sees the window");
    PASSED.store(MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(times(&runtime, &card), ["↻ 1h 35m"]);
    PASSED.store(31 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(times(&runtime, &card), ["↻ 1h 5m"]);
    // Nothing was asked for it, and the closed page wakes nobody.
    assert_eq!(asked(main_of(&runtime)), 0);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_settings(Page::Providers);
    });
    settle(&mut runtime);
    assert_eq!(next(&mut runtime, true), None);
}

fn done(runtime: &mut Runtime<App>) {
    answer(runtime, REFRESH, Ok(json!({"providers": []})));
}

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let all = runtime.elements();
    all.iter().any(|one| one.text.as_deref() == Some(words))
}

/// Codex's session was read again: this much is used, until then.
fn read_again(runtime: &mut Runtime<App>, checked: &'static str, used: u8, resets: Value) {
    reported(runtime, move |provider: &mut Value| {
        if provider["driver"] == "codex" {
            let limits = &mut provider["usageLimits"];
            limits["checkedAt"] = json!(checked);
            limits["windows"][0]["usedPercent"] = json!(used);
            limits["windows"][0]["resetsAt"] = resets.clone();
        }
    });
}

#[test]
fn a_reset_that_has_passed_is_asked_after_until_a_reading_is_newer() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    let card = card_of_codex(&runtime);
    answer_reads(&mut runtime);
    // Of the resets on the page only that of Codex is looked at here.
    reported(&mut runtime, |provider: &mut Value| {
        if provider["driver"] == "claudeAgent" {
            provider["usageLimits"]["windows"][0]["resetsAt"] = Value::Null;
        }
    });
    PASSED.store(95 * MINUTE + 30_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(times(&runtime, &card), ["Resets momentarily"]);
    assert_eq!(asked(main_of(&runtime)), 0);
    PASSED.store(96 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    // Not what was left before the reset, and no time.
    assert!(times(&runtime, &card).is_empty());
    assert!(says(&runtime, "reset") && says(&runtime, "checking…"));
    assert_eq!(asked(main_of(&runtime)), 1);
    // An older server says nothing of a reading that failed: it is asked again, but not at once.
    done(&mut runtime);
    let start = 96 * MINUTE + 1_000;
    let mut count = 1;
    for wait in [15, 30, 60, 60, 120, 300, 300] {
        let before = PASSED.load(SeqCst);
        PASSED.store(before + (wait - 1) * 1_000, SeqCst);
        settle(&mut runtime);
        assert_eq!(asked(main_of(&runtime)), count, "{wait}");
        PASSED.store(before + wait * 1_000, SeqCst);
        settle(&mut runtime);
        count += 1;
        assert_eq!(asked(main_of(&runtime)), count, "{wait}");
        done(&mut runtime);
    }
    assert!(PASSED.load(SeqCst) - start < 15 * MINUTE);
    // A reading after the reset ends it, though it names no time, as Claude does not for a window
    // that has not begun.
    read_again(&mut runtime, "2026-12-21T13:51:00.000Z", 0, Value::Null);
    assert!(!says(&runtime, "checking…"));
    PASSED.store(200 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), count);
    // The next window's reset is another.
    let next = json!("2026-12-21T15:25:00.000Z");
    read_again(&mut runtime, "2026-12-21T15:20:00.000Z", 9, next);
    PASSED.store(205 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), count + 1);
}

#[test]
fn a_reset_that_passed_while_the_page_was_closed_begins_its_own_steps() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    answer_reads(&mut runtime);
    runtime
        .state
        .main_mut()
        .expect("the main screen")
        .hide_usage_providers(vec![Provider::Claude]);
    PASSED.store(96 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    done(&mut runtime);
    for wait in [15_000, 30_000, 60_000, 60_000, 120_000] {
        PASSED.fetch_add(wait, SeqCst);
        settle(&mut runtime);
        done(&mut runtime);
    }
    let count = asked(main_of(&runtime));
    assert_eq!(count, 6);
    let next = json!("2026-12-21T15:25:00.000Z");
    read_again(&mut runtime, "2026-12-21T13:41:00.000Z", 1, next);
    runtime.update(|app, _| app.main_mut().expect("the main screen").close_page());
    PASSED.store(210 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), count, "nobody looks");
    let before = sent(&runtime, REFRESH).len();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_usage(scenes::NOW + PASSED.load(SeqCst));
    });
    settle(&mut runtime);
    assert_eq!(sent(&runtime, REFRESH).len(), before + 1, "the page's own");
    done(&mut runtime);
    PASSED.fetch_add(14_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), count);
    PASSED.fetch_add(1_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), count + 1);
}

#[test]
fn a_server_that_reads_again_by_itself_is_left_to_it() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    answer_reads(&mut runtime);
    set_capability(&mut runtime);
    PASSED.store(96 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    PASSED.store(97 * MINUTE + 30_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 0);
    // It may be told to do nothing by itself: then once, as somebody looks at the page.
    PASSED.store(97 * MINUTE + 31_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 1);
    done(&mut runtime);
    PASSED.store(150 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 1);
}

#[test]
fn a_machine_that_is_there_again_is_asked_at_once() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    answer_reads(&mut runtime);
    PASSED.store(96 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    done(&mut runtime);
    for wait in [15_000, 30_000, 60_000] {
        PASSED.fetch_add(wait, SeqCst);
        settle(&mut runtime);
        done(&mut runtime);
    }
    assert_eq!(asked(main_of(&runtime)), 4);
    let connect = |runtime: &mut Runtime<App>, state: Connection| {
        runtime.update(move |app, tx| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            view.connection = state;
            main.show(view, tx);
        });
        settle(runtime);
    };
    connect(&mut runtime, Connection::Connecting { failures: 1 });
    PASSED.fetch_add(20_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 4, "it cannot be asked");
    connect(&mut runtime, Connection::Connected { failures: 0 });
    assert_eq!(asked(main_of(&runtime)), 5);
    done(&mut runtime);
    // And so when the computer is on another network, but not each time that one comes and goes.
    let wifi = NetworkStatus::new(true, false, false, NetworkKind::Wifi);
    for _ in 0..5 {
        runtime.state.network_changed(NetworkStatus::OFFLINE);
        runtime.state.network_changed(wifi);
        PASSED.fetch_add(2_000, SeqCst);
        settle(&mut runtime);
    }
    assert_eq!(asked(main_of(&runtime)), 5);
    PASSED.fetch_add(5_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 6);
    // What the server refuses it is not asked again for that.
    answer(
        &mut runtime,
        REFRESH,
        refused("EnvironmentAuthorizationError"),
    );
    runtime.state.network_changed(wifi);
    PASSED.fetch_add(5 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 6);
}

fn refused(tag: &str) -> Result<Value, Refusal> {
    Err(Refusal {
        tag: tag.to_owned(),
        text: "no".to_owned(),
    })
}

fn set_capability(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["limitsReadAfterReset"] = json!(true);
    main.set_config(&config);
    settle(runtime);
}

/// How often the page asks within an hour in which `each` ends every reading: from one moment at
/// which something is due to the next.
fn hour(runtime: &mut Runtime<App>, passed: &AtomicI64, each: impl Fn(&mut Runtime<App>)) -> usize {
    let start = passed.load(SeqCst);
    let first = asked(main_of(runtime));
    let mut seen = first;
    loop {
        settle(runtime);
        let count = asked(main_of(runtime));
        if count > seen {
            seen = count;
            assert!(seen - first < 100, "it goes round");
            each(runtime);
            continue;
        }
        let wait = next(runtime, true).expect("the page is seen");
        let wait = i64::try_from(wait.as_millis())
            .expect("a short time")
            .max(1);
        if passed.load(SeqCst) + wait - start >= 60 * MINUTE {
            return seen - first;
        }
        passed.fetch_add(wait, SeqCst);
    }
}

/// An hour in which every reading comes to nothing: the bound of what one account costs, as each
/// may start a program on the machine.
#[test]
fn an_hour_of_readings_that_bring_nothing_has_a_bound() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    for named_again in [false, true] {
        PASSED.store(0, SeqCst);
        let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
        answer_reads(&mut runtime);
        runtime
            .state
            .main_mut()
            .expect("the main screen")
            .hide_usage_providers(vec![Provider::Claude]);
        PASSED.store(96 * MINUTE + 1_000, SeqCst);
        let count = hour(&mut runtime, &PASSED, |runtime| {
            done(runtime);
            if named_again {
                let now = iso(scenes::NOW + PASSED.load(SeqCst));
                reported(runtime, |provider: &mut Value| {
                    provider["usageLimits"]["checkedAt"] = json!(now);
                });
            }
        });
        assert_eq!(count, 17, "the provider names the old one: {named_again}");
    }
}

#[test]
fn a_hidden_provider_does_not_make_the_shown_one_asked_more_often() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let start = || {
        PASSED.store(0, SeqCst);
        let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
        answer_reads(&mut runtime);
        // Claude's own reset passes half an hour after that of Codex.
        runtime
            .state
            .main_mut()
            .expect("the main screen")
            .hide_usage_providers(vec![Provider::Claude]);
        PASSED.store(133 * MINUTE, SeqCst);
        runtime
    };
    let mut runtime = start();
    assert_eq!(hour(&mut runtime, &PASSED, done), 17);
    let mut runtime = start();
    let count = hour(&mut runtime, &PASSED, |runtime| {
        answer(runtime, REFRESH, refused("EnvironmentAuthorizationError"));
    });
    assert_eq!(count, 1);
}

/// A read of a hub makes a call for every account of it.
#[test]
fn a_hub_is_asked_after_every_five_minutes_at_most() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    answer_reads(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["usageLimitSources"] = json!([{"id": "hub", "kind": "cliproxy", "label": "Hub",
            "checkedAt": "2026-12-21T11:59:00.000Z", "accounts": [{"id": "h", "driver": "codex",
                "email": "hub@example.com", "usageLimits": {
                    "checkedAt": "2026-12-21T11:59:00.000Z", "windows": [
                        {"id": "primary", "kind": "session", "label": "Session",
                            "usedPercent": 100, "resetsAt": "2026-12-21T12:10:00.000Z",
                            "windowDurationMins": 300}]}}]}]);
        main.set_config(&config);
    });
    set_capability(&mut runtime);
    PASSED.store(10 * MINUTE + 1_000, SeqCst);
    assert_eq!(hour(&mut runtime, &PASSED, done), 12);
}

#[test]
fn it_says_checking_only_where_something_checks() {
    let mut runtime = scene_timed("limits-reset", || scenes::NOW);
    runtime.click("limits-fold-0");
    settle(&mut runtime);
    // The usage page is not open, and this server does not see to it by itself.
    assert!(says(&runtime, "not read yet") && !says(&runtime, "checking…"));
    set_capability(&mut runtime);
    assert!(says(&runtime, "checking…") && !says(&runtime, "not read yet"));
    runtime.state.network_changed(NetworkStatus::OFFLINE);
    settle(&mut runtime);
    assert!(says(&runtime, "not read yet"));
}

#[test]
fn a_refresh_that_read_nothing_says_so_for_a_while() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    answer_reads(&mut runtime);
    let note = |runtime: &Runtime<App>, driver: &str| {
        let key = format!("usage-unread-{driver}");
        let all = runtime.elements();
        let one = all.iter().find(|one| one.key.as_deref() == Some(&key));
        one.and_then(|one| one.text.clone())
    };
    runtime.click("usage-refresh");
    settle(&mut runtime);
    done(&mut runtime);
    assert_eq!(note(&runtime, "codex"), None, "the numbers may still come");
    read_again(&mut runtime, "2026-12-21T12:00:00.000Z", 24, Value::Null);
    PASSED.store(1_500, SeqCst);
    settle(&mut runtime);
    assert_eq!(note(&runtime, "codex"), None, "it was read");
    let words = note(&runtime, "claudeAgent").expect("what could not be read");
    assert!(
        words.starts_with("Could not read Work and Spare just now. Last read: "),
        "{words}"
    );
    PASSED.store(MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(note(&runtime, "claudeAgent"), None);
    // Much later it says from when the numbers are, without having been asked.
    PASSED.store(40 * MINUTE, SeqCst);
    settle(&mut runtime);
    let words = note(&runtime, "claudeAgent").expect("an old reading");
    assert!(words.starts_with("Work and Spare: last read "), "{words}");
}

#[test]
fn a_reset_is_asked_after_while_the_week_is_spent() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    answer_reads(&mut runtime);
    reported(&mut runtime, |provider: &mut Value| {
        if provider["driver"] == "codex" {
            provider["usageLimits"]["windows"][1]["usedPercent"] = json!(100);
        }
    });
    PASSED.store(96 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 1, "the session's own reset");
}

#[test]
fn a_quota_of_a_source_is_asked_after() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    answer_reads(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["usageLimitSources"] = json!([{"id": "quotas", "kind": "http",
            "label": "Gateway", "accounts": [], "checkedAt": "2026-12-21T11:59:00.000Z",
            "quotaAccounts": [{"id": "q", "label": "The team", "windows": [
                {"id": "day", "kind": "session", "label": "Day", "usedPercent": 40,
                    "resetsAt": "2026-12-21T12:10:00.000Z", "windowDurationMins": 1440}]}]}]);
        main.set_config(&config);
    });
    settle(&mut runtime);
    // No server sees to its sources by itself.
    set_capability(&mut runtime);
    PASSED.store(10 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 1);
    done(&mut runtime);
    PASSED.fetch_add(15_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 2);
}

#[test]
fn a_reset_is_asked_after_again_when_the_server_was_not_reached() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    answer_reads(&mut runtime);
    PASSED.store(96 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    answer(&mut runtime, REFRESH, refused(NOT_REACHED));
    PASSED.store(97 * MINUTE + 1_000, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 2);
    // What the server itself refuses is not asked each minute.
    answer(
        &mut runtime,
        REFRESH,
        refused("EnvironmentAuthorizationError"),
    );
    PASSED.store(98 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 2);
}

#[test]
fn a_reset_is_not_asked_after_while_a_read_runs() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("usage-limits", || scenes::NOW + PASSED.load(SeqCst));
    assert_eq!(sent(&runtime, REFRESH).len(), 1, "the page's own read");
    PASSED.store(96 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(sent(&runtime, REFRESH).len(), 1);
    // It may have been from before the reset, so its end does not settle it.
    answer_reads(&mut runtime);
    PASSED.store(97 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(asked(main_of(&runtime)), 1);
}

#[test]
fn another_chosen_machine_is_asked_after_its_own_resets() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let timed = scene_timed("usage-many", || scenes::NOW + PASSED.load(SeqCst));
    let at = "2026-12-21T11:59:00.000Z";
    let told = [(at, "one@example.com"), (at, "two@example.com")];
    let mut runtime = set_up(timed, told);
    let finish = |main: &mut Main| {
        let Server::Scripted(actions) = &main.server else {
            panic!("a scripted server");
        };
        let numbers: Vec<u64> = { actions.iter() }
            .filter_map(|one| match one {
                Action::Call { number, call } if call.method == REFRESH => Some(*number),
                _ => None,
            })
            .collect();
        for number in numbers {
            main.heard(talia_native_client::Event::Answered {
                number,
                answer: Ok(json!({"providers": []})),
            });
        }
    };
    finish(runtime.state.main_mut().expect("the main screen"));
    finish(tower(&mut runtime));
    settle(&mut runtime);
    let before = [asked(main_of(&runtime)), asked(tower(&mut runtime))];
    for minutes in [96, 97] {
        PASSED.store(minutes * MINUTE + 1_000, SeqCst);
        settle(&mut runtime);
        let now = [asked(main_of(&runtime)), asked(tower(&mut runtime))];
        assert_eq!(now, before.map(|count| count + 1));
    }
}

#[test]
fn the_rows_of_the_details_card_say_when_and_go_down() {
    static PASSED: AtomicI64 = AtomicI64::new(0);
    let mut runtime = scene_timed("limits-plain", || scenes::NOW + PASSED.load(SeqCst));
    assert_eq!(times(&runtime, "limit-five_hour"), ["↻ 3h 0m"]);
    assert_eq!(times(&runtime, "limit-seven_day"), ["↻ 2d 19h"]);
    assert_eq!(next(&mut runtime, true), Some(Duration::from_secs(60)));
    // Behind the settings nobody sees it.
    let settings = |runtime: &mut Runtime<App>, open: bool| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            if open {
                main.open_settings(Page::Providers);
            } else {
                main.close_settings();
            }
        });
        settle(runtime);
    };
    settings(&mut runtime, true);
    assert_eq!(next(&mut runtime, true), None, "the settings cover it");
    settings(&mut runtime, false);
    assert_eq!(next(&mut runtime, true), Some(Duration::from_secs(60)));
    PASSED.store(MINUTE, SeqCst);
    settle(&mut runtime);
    assert_eq!(times(&runtime, "limit-five_hour"), ["↻ 2h 59m"]);
    PASSED.store(180 * MINUTE - 1, SeqCst);
    settle(&mut runtime);
    assert_eq!(times(&runtime, "limit-five_hour"), ["↻ now"]);
    PASSED.store(180 * MINUTE, SeqCst);
    settle(&mut runtime);
    assert!(times(&runtime, "limit-five_hour").is_empty());
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").hide_details(true);
    });
    settle(&mut runtime);
    assert_eq!(next(&mut runtime, true), None, "the card is put away");
}

#[test]
fn rows_behind_a_shut_fold_wake_nobody() {
    let mut runtime = scene_timed("limits", || scenes::NOW);
    assert_eq!(next(&mut runtime, true), None);
    runtime.click("limits-fold-0");
    settle(&mut runtime);
    assert!(next(&mut runtime, true).is_some());
}

/// The time gives way to a name, never the other way round.
#[test]
fn a_time_in_the_card_cuts_nothing() {
    for scene in [
        "limits-plain",
        "limits",
        "limits-two",
        "limits-long",
        "limits-ninety",
    ] {
        let mut runtime = scene_timed(scene, || scenes::NOW);
        for fold in ["limits-fold-0", "limits-fold-1"] {
            let shut = runtime
                .elements()
                .into_iter()
                .any(|one| one.key.as_deref() == Some(fold) && one.expanded == Some(false));
            if shut {
                runtime.click(fold);
                settle(&mut runtime);
            }
        }
        let all = runtime.elements();
        let rows = all.iter().filter(|one| {
            { one.key.as_deref() }
                .is_some_and(|key| key.starts_with("limit-") && !key.starts_with("limits-"))
        });
        let mut seen = 0;
        for row in rows {
            seen += 1;
            let inside = format!("{}/", row.path);
            let words = || { all.iter() }.filter(|one| one.path.starts_with(&inside));
            let time =
                words().any(|one| { one.text.as_deref() }.is_some_and(|it| it.contains('↻')));
            let cut = words().any(|one| one.text_cut);
            assert!(!(time && cut), "{scene}: {:?}", row.label);
        }
        assert!(seen > 0, "{scene}");
    }
}

/// The page covers the panes, also one that shows a terminal.
#[test]
fn the_page_over_a_terminal_counts_too() {
    let mut runtime = scene_timed("terminal", || scenes::NOW);
    assert!(main_of(&runtime).held().is_some(), "a terminal's tab");
    assert_eq!(next(&mut runtime, true), None);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_usage(scenes::NOW);
    });
    settle(&mut runtime);
    assert_eq!(next(&mut runtime, true), Some(Duration::from_secs(60)));
}

/// After a reset a row says only that it was not read yet: with more the name is cut.
#[test]
fn a_reset_cuts_no_name_in_the_card() {
    let mut runtime = scene_timed("limits-two", || scenes::NOW + 30 * 1_440 * MINUTE);
    for fold in ["limits-fold-0", "limits-fold-1"] {
        let mut all = runtime.elements().into_iter();
        if all.any(|one| one.key.as_deref() == Some(fold) && one.expanded == Some(false)) {
            runtime.click(fold);
            settle(&mut runtime);
        }
    }
    let all = runtime.elements();
    let rows = all.iter().filter(|one| {
        { one.key.as_deref() }
            .is_some_and(|key| key.starts_with("limit-") && !key.starts_with("limit-time"))
    });
    let mut seen = 0;
    for row in rows {
        seen += 1;
        let said = row.label.as_deref().unwrap_or_default();
        assert!(said.contains("reset, not read yet"), "{said}");
        let inside = format!("{}/", row.path);
        let words: Vec<_> = { all.iter() }
            .filter(|one| one.path.starts_with(&inside) && one.text.is_some())
            .collect();
        assert!(!words[0].text_cut, "the name of the window: {said}");
        let words: Vec<_> = { words.iter() }
            .filter_map(|one| one.text.as_deref())
            .collect();
        assert!(
            words.contains(&"not read yet") && !words.contains(&"reset"),
            "{words:?}"
        );
    }
    assert!(seen > 0);
}
