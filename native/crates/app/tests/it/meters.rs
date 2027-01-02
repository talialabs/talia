//! The details card's session, week and context rows.

use std::sync::Arc;

use rune::{Color, ElementInfo, Runtime};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::{App, Main, Screen, Server};
use talia_native_client::connection::State;
use talia_native_client::shell::ShellView;
use talia_native_client::{Action, Event, Store, View};

use crate::double_press::wait;
use crate::window::{actions, main_of};
use crate::{FRAME, goes_on, scene, scene_folder, scene_in, scene_timed, settle};

fn find(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key) && !one.exiting)
}

fn at(runtime: &Runtime<App>, key: &str) -> ElementInfo {
    find(runtime, key).unwrap_or_else(|| panic!("no {key}"))
}

fn said(runtime: &Runtime<App>, key: &str) -> String {
    at(runtime, key).label.unwrap_or_default()
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    at(runtime, key);
    runtime.click(key);
    settle(runtime);
}

/// The colour of `words` drawn inside the element with `key`.
fn ink(runtime: &Runtime<App>, key: &str, words: &str) -> Color {
    let inside = format!("{}/", at(runtime, key).path);
    let mut all = runtime.elements().into_iter();
    let found = all.find(|one| one.path.starts_with(&inside) && one.text.as_deref() == Some(words));
    let found = found.unwrap_or_else(|| panic!("no {words} in {key}"));
    found.text_color.expect("a colour of the words")
}

#[test]
fn a_provider_with_a_session_and_a_week_has_a_plain_row_for_each() {
    let runtime = scene("limits-plain");
    assert!(said(&runtime, "limit-five_hour").starts_with("Session: 62% left"));
    assert!(said(&runtime, "limit-seven_day").starts_with("Weekly: 39% left"));
    assert!(runtime.find("limits-fold-0").is_none());
    for key in ["limit-five_hour", "limit-seven_day", "context-parts"] {
        assert!((at(&runtime, key).rect[3] - 28.0).abs() < 0.5, "{key}");
    }
    // The button that compacts stands beside the context's row, not in it.
    let row = at(&runtime, "context-parts").rect;
    let compact = at(&runtime, "compact").rect;
    assert_eq!([compact[2], compact[3]], [24.0, 24.0]);
    assert!((compact[0] - (row[0] + row[2]) - 4.0).abs() < 0.5);
    let bar = at(&runtime, "context-bar").rect;
    assert!(bar[2] > 76.0, "the bar takes the free width: {bar:?}");
}

#[test]
fn more_windows_than_two_stand_behind_one_row_that_is_shut_at_first() {
    let mut runtime = scene("limits");
    assert_eq!(said(&runtime, "limits-fold-0"), "Weekly, 59% left");
    assert_eq!(at(&runtime, "limits-fold-0").expanded, Some(false));
    assert!(runtime.find("limit-five_hour").is_none());
    press(&mut runtime, "limits-fold-0");
    assert_eq!(said(&runtime, "limits-fold-0"), "Usage limits");
    assert!(said(&runtime, "limit-five_hour").starts_with("Session: 54% left"));
    assert!(said(&runtime, "limit-seven_day").starts_with("Weekly: 59% left"));
    assert!(said(&runtime, "limit-seven_day_fable").starts_with("Weekly · Fable: 88% left"));
    press(&mut runtime, "limits-fold-0");
    assert!(runtime.find("limit-five_hour").is_none());
}

#[test]
fn an_opened_row_of_limits_stays_open_for_its_server_alone() {
    let folder = scene_folder();
    let started = || {
        let mut runtime = scene("limits");
        let store = Store::in_home(&folder);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.load_preferences(store);
        });
        settle(&mut runtime);
        runtime
    };
    let mut first = started();
    press(&mut first, "limits-fold-0");
    drop(first);
    let mut again = started();
    assert!(again.find("limit-five_hour").is_some());
    again.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["environment"] = json!({"environmentId": "another", "label": "Another"});
        main.set_config(&config);
    });
    settle(&mut again);
    assert!(again.find("limit-five_hour").is_none(), "another machine");
}

/// Until the server has spoken: the model and its effort stand there as they will, the limits are
/// said to be old, and nothing can be chosen by what may not hold any more.
#[test]
fn a_start_shows_the_model_and_the_last_limits_before_the_server_has_spoken() {
    let mut runtime = scene("limits-plain");
    let hear = |runtime: &mut Runtime<App>, kept: bool, config: &Value| {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            if kept {
                main.heard(Event::KeptConfig(config.clone()));
            } else {
                main.set_config(config);
            }
        });
        settle(runtime);
    };
    let labels = |runtime: &Runtime<App>| ["model", "effort"].map(|key| said(runtime, key));
    let config = |used: u8| {
        let mut one = login("claudeAgent", self::used(used));
        one["models"][0]["capabilities"] = json!({"optionDescriptors": [
            {"id": "effort", "label": "Effort", "type": "select", "options": [
                {"id": "low", "label": "Low"},
                {"id": "high", "label": "High", "isDefault": true}]}]});
        json!({"providers": [one], "settings": {}})
    };
    hear(&mut runtime, false, &config(38));
    let live = labels(&runtime);
    assert!(!said(&runtime, "limit-five_hour").contains("Last read"));

    // A start: nothing was said yet.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.view.catalog = Arc::default();
    });
    hear(&mut runtime, false, &Value::Null);
    assert!(find(&runtime, "effort").is_none());
    assert!(find(&runtime, "limits").is_none());
    hear(&mut runtime, true, &config(38));
    assert_eq!(labels(&runtime), live);
    let row = said(&runtime, "limit-five_hour");
    assert!(row.starts_with("Session: 62% left"), "{row}");
    assert!(row.contains("Last read: "), "{row}");
    let old = ink(&runtime, "limit-five_hour", "62%");
    assert!(at(&runtime, "effort").focusable, "one hears why it is off");
    runtime.click("effort");
    settle(&mut runtime);
    assert!(
        main_of(&runtime).menu().is_none(),
        "its list is the server's"
    );
    assert!(!main_of(&runtime).server_config().loaded());

    hear(&mut runtime, false, &config(5));
    assert_eq!(labels(&runtime), live);
    let row = said(&runtime, "limit-five_hour");
    assert!(row.starts_with("Session: 95% left"), "{row}");
    assert!(!row.contains("Last read"), "{row}");
    assert_ne!(ink(&runtime, "limit-five_hour", "95%"), old);
    press(&mut runtime, "effort");
    assert!(main_of(&runtime).menu().is_some());
}

/// The very first start: nothing was kept, and the server says its list before its configuration.
/// Nothing is guessed, and what is there then does not move when the rest comes.
#[test]
fn the_first_start_corrects_nothing_it_has_shown() {
    for size in [(1360.0, 860.0), (400.0, 860.0)] {
        let mut runtime = scene_in("limits-plain", size, || talia_native::scenes::NOW);
        let config = main_of(&runtime).server_config().value().clone();
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.view.catalog = Arc::default();
            main.view.connection = State::Connected { failures: 0 };
            main.set_config(&Value::Null);
            main.heard(Event::NoKeptConfig);
        });
        settle(&mut runtime);
        for guessed in ["model", "effort", "limits", "machine-server", "sign-claude"] {
            assert!(find(&runtime, guessed).is_none(), "{guessed} at {size:?}");
        }
        let all = |runtime: &Runtime<App>| {
            let drawn = runtime.elements().into_iter().filter(|one| !one.exiting);
            let words = drawn.filter_map(|one| Some((one.text?, one.rect)));
            words.collect::<Vec<_>>()
        };
        let first = all(&runtime);
        assert!(first.len() > 5, "{first:?}");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.set_config(&config);
        });
        settle(&mut runtime);
        assert!(find(&runtime, "model").is_some());
        let last = all(&runtime);
        for (words, rect) in first {
            let stays = { last.iter() }.any(|(said, at)| {
                *said == words && at.iter().zip(rect).all(|(a, b)| (a - b).abs() < 0.5)
            });
            assert!(stays, "{words} at {rect:?} in {size:?}: {last:?}");
        }
        if size.0 > 1_000.0 {
            for came in ["limits", "machine-server", "sign-claude"] {
                assert!(find(&runtime, came).is_some(), "{came}");
            }
        }
    }
}

/// A server that cannot be reached will not say it: then a guess is better than nothing.
#[test]
fn without_a_connection_the_model_is_named_as_well_as_it_is_known() {
    let mut runtime = scene("limits-plain");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.view.catalog = Arc::default();
        main.view.connection = State::Connecting { failures: 1 };
        main.set_config(&Value::Null);
        main.heard(Event::NoKeptConfig);
    });
    settle(&mut runtime);
    assert!(find(&runtime, "model").is_some());
}

/// A server that this computer has never seen: its list and its configuration are on their way.
fn never_seen(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        main.view.connection = State::Connected { failures: 0 };
        main.heard(Event::NoKeptConfig);
        app.screen = Screen::Main(Box::new(main));
    });
    settle(runtime);
}

fn show(runtime: &mut Runtime<App>, view: &View) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.show(view.clone(), tx);
    });
}

/// Until the list is there nobody knows which thread is opened, and whether the card is beside it:
/// the message field comes with the list and is at its place at once, also where there is no thread.
#[test]
fn the_message_field_comes_at_its_place_with_the_first_list() {
    for empty in [false, true] {
        let mut runtime = scene("limits-plain");
        let mut view = main_of(&runtime).view.clone();
        if empty {
            view.thread = None;
            view.shell = Arc::new(ShellView {
                loaded: true,
                ..ShellView::default()
            });
        }
        never_seen(&mut runtime);
        assert!(find(&runtime, "composer").is_none());
        show(&mut runtime, &view);
        runtime.frame(FRAME);
        let first = at(&runtime, "composer").rect;
        settle(&mut runtime);
        assert_eq!(at(&runtime, "composer").rect, first, "no thread: {empty}");
        assert_eq!(find(&runtime, "card-surface").is_none(), empty);
    }
}

/// What wakes the window by itself, and polls.
fn poll(runtime: &mut Runtime<App>) {
    runtime.update(|app, tx| {
        talia_native::app::poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// A machine that has to approve this device first is asked again every four seconds, and a press on
/// "Retry now" counts no failure either: what was shown when the first attempt was over stays.
#[test]
fn what_is_shown_after_the_first_attempt_stays_while_it_is_tried_again() {
    let mut runtime = scene("limits-plain");
    let view = main_of(&runtime).view.clone();
    never_seen(&mut runtime);
    let attempt = |runtime: &mut Runtime<App>, state: State| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.view.connection = state;
        poll(runtime);
    };
    // The very first one: nothing is over yet, however often the window wakes.
    for _ in 0..2 {
        attempt(&mut runtime, State::Connecting { failures: 0 });
        assert!(find(&runtime, "composer").is_none());
    }
    for _ in 0..2 {
        let reason = "Approve this device on the machine.".into();
        attempt(
            &mut runtime,
            State::Waiting {
                failures: 0,
                reason,
            },
        );
        let waits = at(&runtime, "composer").rect;
        attempt(&mut runtime, State::Connecting { failures: 0 });
        assert_eq!(at(&runtime, "composer").rect, waits);
    }
    // The same of the model, in a thread whose server has not said its configuration.
    show(&mut runtime, &view);
    attempt(&mut runtime, State::Connecting { failures: 0 });
    assert!(find(&runtime, "model").is_some());
}

/// The list of models has no button yet, and nothing in it: its key does nothing.
#[test]
fn the_key_of_the_models_waits_for_the_configuration() {
    let mut runtime = scene("limits-plain");
    let view = main_of(&runtime).view.clone();
    let config = main_of(&runtime).server_config().value().clone();
    never_seen(&mut runtime);
    show(&mut runtime, &view);
    settle(&mut runtime);
    let toggle = |runtime: &mut Runtime<App>| {
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("the main screen");
            main.run_command("modelPicker.toggle", talia_native::scenes::NOW, tx);
        });
        settle(runtime);
    };
    toggle(&mut runtime);
    assert!(main_of(&runtime).menu().is_none());
    runtime.update(|app, _| app.main_mut().expect("the main screen").set_config(&config));
    toggle(&mut runtime);
    assert!(main_of(&runtime).menu().is_some());
}

/// With "Usage limits" first all of the card waits for them: it does not say that nothing is chosen.
#[test]
fn a_card_that_waits_from_its_first_row_on_does_not_ask_what_to_show() {
    let mut runtime = scene("limits-plain");
    let view = main_of(&runtime).view.clone();
    never_seen(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let first = main.card_order()[0];
        main.move_card_block("usage", first);
    });
    show(&mut runtime, &view);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).card_order()[0], "usage");
    assert!(find(&runtime, "card-surface").is_some());
    assert!(find(&runtime, "card-choose").is_none());
}

/// Rows of a server that is not on the window are in its list too: their signs come as well.
#[test]
fn a_server_beside_the_shown_one_is_not_waited_for_longer() {
    let mut runtime = scene_timed("limits-plain", goes_on);
    never_seen(&mut runtime);
    runtime.update(|app, _| {
        app.put_aside_scripted("there");
        app.screen = Screen::Main(Box::new(Main::new(Server::Scripted(Vec::new()))));
        app.name_scripted("here");
    });
    let waits = |runtime: &mut Runtime<App>| {
        poll(runtime);
        let there = runtime.state.scripted_aside("there").expect("its screen");
        there.waits_for_config()
    };
    assert!(waits(&mut runtime));
    wait(&mut runtime, 5.5);
    assert!(waits(&mut runtime));
    wait(&mut runtime, 1.0);
    assert!(!waits(&mut runtime));
}

/// A server that is connected and says neither its list nor its configuration, as one that is much
/// older: what is known is shown after six seconds, and not before.
#[test]
fn nothing_stays_empty_when_the_server_does_not_speak() {
    // By the real clock, which Rune holds the timers against, it is long until this one.
    fn ahead() -> i64 {
        talia_native::clock() + 3_600_000 + goes_on() - talia_native::scenes::NOW
    }
    let mut runtime = scene_timed("limits-plain", ahead);
    let view = main_of(&runtime).view.clone();
    never_seen(&mut runtime);
    poll(&mut runtime);
    // The window wakes for it by itself: nothing else is due so soon.
    let wakes = runtime.next_wake().expect("a timer").as_secs();
    assert!((3_600..=3_606).contains(&wakes), "in {wakes} s");
    wait(&mut runtime, 4.0);
    poll(&mut runtime);
    assert!(find(&runtime, "composer").is_none());
    wait(&mut runtime, 2.5);
    poll(&mut runtime);
    assert!(find(&runtime, "composer").is_some());
    show(&mut runtime, &view);
    settle(&mut runtime);
    assert!(find(&runtime, "model").is_some());
}

/// An account that is to grant access first: its row is there from the start, and says nothing
/// that the server's answer would take back.
#[test]
fn the_row_that_asks_for_access_is_there_before_the_server_has_spoken() {
    let mut runtime = scene("limits-access");
    let live = at(&runtime, "limits-access").rect;
    let config = main_of(&runtime).server_config().value().clone();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.may_manage(None);
        main.view.catalog = Arc::default();
        main.set_config(&Value::Null);
        main.heard(Event::KeptConfig(config));
    });
    settle(&mut runtime);
    assert_eq!(said(&runtime, "limits-access"), "Limits");
    assert!(find(&runtime, "limits-set-up").is_none());
    let kept = at(&runtime, "limits-access").rect;
    assert_eq!([kept[0], kept[1], kept[3]], [live[0], live[1], live[3]]);
}

/// Where the words of a row stand and how wide they are, by the font they are drawn with.
fn words_of(runtime: &Runtime<App>, key: &str) -> Vec<(String, [f32; 4])> {
    let inside = format!("{}/", at(runtime, key).path);
    let all = runtime.elements().into_iter();
    all.filter(|one| one.path.starts_with(&inside) && !one.exiting)
        .filter_map(|one| Some((one.text?, one.rect)))
        .collect()
}

/// The words of both rows of limits in `name`, none of which is cut or leaves its row.
fn whole_rows(name: &str) -> [Vec<String>; 2] {
    let runtime = scene(name);
    // There a name has all the room it wants.
    let plain = scene("limits-plain");
    ["limit-five_hour", "limit-seven_day"].map(|key| {
        let (words, free) = (words_of(&runtime, key), words_of(&plain, key));
        assert_eq!(words[0].0, free[0].0);
        assert!((words[0].1[2] - free[0].1[2]).abs() < 0.5, "{words:?}");
        let row = at(&runtime, key).rect;
        let mut from = row[0];
        for (said, [x, _, width, _]) in &words {
            assert!(
                *x >= from - 0.5,
                "{said} lies over what is before it: {words:?}"
            );
            from = x + width;
        }
        assert!(from <= row[0] + row[2] + 0.5, "{words:?}");
        words.into_iter().map(|(said, _)| said).collect()
    })
}

#[test]
fn a_kept_limit_whose_reset_has_passed_says_that_and_its_name_is_whole() {
    let [session, week] = whole_rows("limits-kept-reset");
    assert_eq!(session, ["Session", "not read yet"]);
    assert_eq!(week[0], "Weekly");
    assert!(
        week[1].starts_with("read ") && week[1].ends_with('M'),
        "{week:?}"
    );
}

#[test]
fn a_kept_limit_of_another_day_says_which_in_its_row() {
    let [session, week] = whole_rows("limits-kept-yesterday");
    assert_eq!(session, ["Session", "not read yet"]);
    assert_eq!(week, ["Weekly", "read yesterday", "8%", "left"]);
    let [session, week] = whole_rows("limits-kept-days");
    for row in [&session, &week] {
        // The seventeenth, or the day beside it where this computer's clock is far from UTC.
        assert!(row[1].starts_with("read 12/1"), "{row:?}");
        assert_eq!(row.len(), 4, "{row:?}");
    }
    let runtime = scene("limits-kept-days");
    let said = said(&runtime, "limit-seven_day");
    assert!(
        said.contains("Last read: 12/1") && said.ends_with('M'),
        "{said}"
    );
}

/// A login of Claude's with `usage` as its limits, none when `Null`.
fn login(instance: &str, usage: Value) -> Value {
    let mut one = json!({"instanceId": instance, "driver": "claudeAgent", "enabled": true,
        "installed": true, "status": "ready", "auth": {"status": "authenticated"},
        "models": [{"slug": "claude-opus-5-5", "name": "Claude Opus 5.5", "isDefault": true}]});
    if !usage.is_null() {
        one["usageLimits"] = usage;
    }
    one
}

fn used(percent: u8) -> Value {
    json!({"checkedAt": "2026-12-21T11:59:00.000Z", "windows": [
        {"id": "five_hour", "kind": "session", "label": "Session", "usedPercent": percent}]})
}

/// The thread on the second of two logins of one provider, the first of which has 62 % left.
fn second_of_two(runtime: &mut Runtime<App>, usage: Value) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        // One that was added is on because the settings have it.
        main.set_config(&json!({
            "settings": {"providerInstances": {"second": {"driver": "claudeAgent"}}},
            "providers": [login("claudeAgent", used(38)), login("second", usage)]}));
        main.choose_model("second", "claude-opus-5-5");
    });
    settle(runtime);
}

#[test]
fn another_login_of_the_same_provider_never_lends_its_numbers() {
    let mut runtime = scene("limits-plain");
    let lent = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.label.is_some_and(|words| words.contains("62% left")))
    };
    second_of_two(&mut runtime, Value::Null);
    assert!(!lent(&runtime));
    assert!(
        runtime.find("limits").is_none(),
        "nothing was ever reported"
    );
    second_of_two(
        &mut runtime,
        json!({"checkedAt": "2026-12-21T11:59:00.000Z", "windows": [],
            "unavailable": {"reason": "unsupported"}}),
    );
    assert!(!lent(&runtime));
    let row = at(&runtime, "limits-status");
    assert!(
        row.help
            .is_some_and(|words| words.contains("no subscription limits"))
    );
    second_of_two(&mut runtime, used(5));
    assert!(!lent(&runtime));
    assert!(said(&runtime, "limit-five_hour").starts_with("Session: 95% left"));
}

#[test]
fn what_the_server_never_reported_has_no_row_and_no_button() {
    let runtime = scene("limits-never");
    assert!(runtime.find("limits").is_none());
    assert!(said(&runtime, "context-parts").starts_with("Context: N/A"));
    assert!(runtime.find("compact").is_none());
}

#[test]
fn limits_the_server_may_not_read_offer_set_up_to_who_may_allow_it() {
    let mut runtime = scene("limits-access");
    press(&mut runtime, "limits-set-up");
    assert_eq!(main_of(&runtime).page(), Some(Page::Usage));

    let mut runtime = scene("limits-access");
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .may_manage(Some(false))
    });
    settle(&mut runtime);
    assert!(runtime.find("limits-set-up").is_none());
    ink(&runtime, "limits-access", "Unavailable");
}

#[test]
fn a_share_running_short_is_coloured() {
    let plain = scene("limits-plain");
    let eighty = scene("limits-eighty");
    let ninety = scene("limits-ninety");
    let context = |runtime, words| ink(runtime, "context-parts", words);
    let [muted, warning, error] = [
        context(&plain, "38%"),
        context(&eighty, "80%"),
        context(&ninety, "90%"),
    ];
    assert_ne!(muted, warning);
    assert_ne!(warning, error);
    // 20 % left warns, 10 % left is an error.
    let row = |runtime, words| ink(runtime, "limit-five_hour", words);
    assert_ne!(row(&plain, "62%"), row(&eighty, "20%"));
    assert_ne!(row(&eighty, "20%"), row(&ninety, "10%"));
}

/// The commands to compact that the app has sent, with their numbers.
fn compactions(runtime: &Runtime<App>) -> Vec<u64> {
    let all = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "orchestration.dispatchCommand" => {
            Some(*number)
        }
        _ => None,
    });
    all.collect()
}

#[test]
fn a_double_press_on_compact_asks_the_agent_once() {
    let mut runtime = scene("compact");
    // The thread has come to rest, so that it may be compacted.
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = (**view.thread.as_ref().expect("a thread")).clone();
        let done = |id: &str| id != "third" && id != "going";
        thread.items = { thread.items.iter() }
            .filter(|item| done(&item.id))
            .cloned()
            .collect::<Vec<_>>()
            .into();
        thread.runs = { thread.runs.iter() }
            .filter(|run| run.id != "r4")
            .cloned()
            .collect::<Vec<_>>()
            .into();
        view.thread = Some(Arc::new(thread));
        let mut shell = (*view.shell).clone();
        for row in &mut shell.threads {
            Arc::make_mut(row).turn_over = true;
        }
        view.shell = shell.into();
        main.show(view, tx);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).compact_unavailable(), None);
    let [x, y, width, height] = at(&runtime, "compact").rect;
    let [x, y] = [x + width / 2.0, y + height / 2.0];
    let click = |runtime: &mut Runtime<App>| {
        runtime.pointer_down(x, y);
        runtime.frame(FRAME);
        runtime.pointer_up(x, y);
        runtime.frame(FRAME);
    };
    click(&mut runtime);
    let first = compactions(&runtime);
    assert_eq!(first.len(), 1);
    // The server has taken it before the second press of the pair arrives.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number: first[0],
            answer: Ok(json!({"sequence": 1})),
        });
    });
    runtime.frame(FRAME);
    assert_eq!(main_of(&runtime).compact_unavailable(), None);
    click(&mut runtime);
    assert_eq!(compactions(&runtime).len(), 1);
}
