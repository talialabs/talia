//! A thread of a linked machine read through the shown server, with made-up answers for each
//! state.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::{Env, Runtime, TextEdit};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::http::{environment, pair_blocking_expecting};
use talia_native_client::pairing::Pairing;
use talia_native_client::{Action, Event, NOT_REACHED, News, Refusal, Session, Store};
use talia_native_testing::{Home, Server, call, token_of};

use crate::follow_end::{MARK, WORDS, glides, watch};
use crate::server::{now, until};
use crate::window::actions;
use crate::{FRAME, enter, scene, settle};

const ROW: &str = "subagent-open:remote:env-tide:tide-thread";

fn says(runtime: &Runtime<App>, words: &str) -> bool {
    let mut elements = runtime.elements().into_iter();
    elements.any(|one| {
        one.accessible_name.is_some_and(|name| name.contains(words))
            || one.text.as_deref().is_some_and(|text| text.contains(words))
    })
}

/// The path of the element that is called so.
fn named(runtime: &Runtime<App>, label: &str) -> String {
    let elements = runtime.elements();
    let found = { elements.iter() }.find(|one| one.label.as_deref() == Some(label));
    found.expect(label).path.clone()
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

fn follows(runtime: &Runtime<App>) -> Vec<(u64, Value)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Follow { number, follow } if follow.method == "peerLinks.subscribeThread" => {
            Some((*number, follow.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn calls(runtime: &Runtime<App>, method: &str) -> Vec<(u64, Value)> {
    let sent = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == method => {
            Some((*number, call.payload.clone()))
        }
        _ => None,
    });
    sent.collect()
}

fn heard(runtime: &mut Runtime<App>, event: Event) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(event);
    });
    settle(runtime);
}

fn streamed(runtime: &mut Runtime<App>, number: u64, news: News) {
    heard(runtime, Event::Streamed { number, news });
}

fn item(id: &str, kind: &str, ordinal: i64, more: Value) -> Value {
    let mut item = json!({"id": id, "type": kind, "runId": "far-run", "ordinal": ordinal,
        "status": "completed"});
    if let (Some(item), Value::Object(more)) = (item.as_object_mut(), more) {
        item.extend(more);
    }
    item
}

fn listed(item: &Value) -> Value {
    json!({"position": 0, "visibility": "local", "sourceThreadId": "tide-thread",
        "sourceItemId": item["id"], "item": item})
}

/// The id `first-words` is also an item of the thread of this window.
fn snapshot() -> Value {
    let items = [
        item(
            "first-words",
            "assistant_message",
            2,
            json!({"text": "High water is at four."}),
        ),
        item(
            "far-command",
            "command_execution",
            3,
            json!({"input": "cat tables/december.txt"}),
        ),
    ];
    let visible: Vec<Value> = items.iter().map(listed).collect();
    json!({"kind": "snapshot", "snapshotSequence": 7,
    "historyCursor": "before", "hasMoreHistory": true,
    "projection": {
        "thread": {"id": "tide-thread", "title": "Tides of December"},
        "runs": [{"id": "far-run", "status": "running"}],
        "turnItems": items, "visibleTurnItems": visible,
    }})
}

/// The panel's row of the task on the machine this app is not paired with, pressed.
fn opened() -> (Runtime<App>, u64) {
    opened_in(scene("subagent-panel-linked"))
}

fn opened_in(mut runtime: Runtime<App>) -> (Runtime<App>, u64) {
    press(&mut runtime, ROW);
    let follows = follows(&runtime);
    let (number, payload) = follows.last().expect("a stream").clone();
    assert_eq!(payload["environmentId"], "env-tide");
    assert_eq!(payload["threadId"], "tide-thread");
    assert_eq!(payload["acceptTextDeltas"], true);
    assert_eq!(payload["acceptCompactTurnItems"], true);
    assert_eq!(payload["acceptCompactItemBodies"], true);
    (runtime, number)
}

#[test]
fn a_press_on_the_row_reads_the_thread_and_offers_nothing_to_write_in() {
    let (mut runtime, number) = opened();
    assert!(says(&runtime, "Reading from Tide…"));
    assert!(says(&runtime, "Read-only"));
    assert!(says(&runtime, "on Tide"));
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    assert!(says(&runtime, "Tides of December"));
    assert!(says(&runtime, "High water is at four."));
    assert!(says(&runtime, "Working"));
    for label in ["Subagent message", "Side chat message"] {
        let elements = runtime.elements();
        assert!(
            !elements
                .iter()
                .any(|one| one.label.as_deref() == Some(label))
        );
    }
    // Back to the panel: the stream is let go, what was read stays.
    let path = named(&runtime, "Back to subagents");
    press(&mut runtime, &path);
    let gone = actions(&runtime)
        .iter()
        .any(|action| matches!(action, Action::Unfollow { number: one } if *one == number));
    assert!(gone);
    press(&mut runtime, ROW);
    assert!(says(&runtime, "High water is at four."));
}

/// A command that another machine's agent wrote is never one press away from this server's shell.
#[test]
fn a_shell_block_of_the_other_machine_is_not_offered_to_be_run() {
    let (mut runtime, number) = opened();
    let words = "```sh\necho far-machine\n```\n";
    let block = item("far-block", "assistant_message", 4, json!({"text": words}));
    let mut snapshot = snapshot();
    let projection = &mut snapshot["projection"];
    for (list, one) in [
        ("turnItems", block.clone()),
        ("visibleTurnItems", listed(&block)),
    ] {
        let list = projection[list].as_array_mut().expect("a list");
        list.push(one);
    }
    streamed(&mut runtime, number, News::Values(vec![snapshot]));
    assert!(says(&runtime, "Copy code"), "the block is drawn");
    assert!(!says(&runtime, "Run in terminal"));
}

#[test]
fn earlier_turns_and_whole_items_are_asked_over_the_link() {
    let (mut runtime, number) = opened();
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    let asked = calls(&runtime, "peerLinks.threadHistoryPage");
    let asked = match asked.first() {
        Some(asked) => asked.clone(),
        None => {
            let path = named(&runtime, "Load earlier turns");
            press(&mut runtime, &path);
            let asked = calls(&runtime, "peerLinks.threadHistoryPage");
            asked.first().expect("a page").clone()
        }
    };
    assert_eq!(asked.1["cursor"], "before");
    assert_eq!(asked.1["environmentId"], "env-tide");
    assert_eq!(asked.1["acceptCompactItemBodies"], true);
    let older = item(
        "far-older",
        "assistant_message",
        1,
        json!({"text": "I opened the table."}),
    );
    let page = json!({"items": [listed(&older)], "nextCursor": null, "hasMoreHistory": false,
        "snapshotSequence": 7});
    heard(
        &mut runtime,
        Event::Answered {
            number: asked.0,
            answer: Ok(page),
        },
    );
    assert!(says(&runtime, "I opened the table."));

    // What the turn does right now is one line, and the step stands in it.
    let line = named_beginning(&runtime, "Running cat", true);
    press(&mut runtime, &line);
    assert!(calls(&runtime, "peerLinks.threadItem").is_empty());
    let command = named_beginning(&runtime, "Ran command", false);
    press(&mut runtime, &command);
    let asked = calls(&runtime, "peerLinks.threadItem");
    // The id the thread's own machine has, without what this window puts before it.
    assert_eq!(asked[0].1["itemId"], "far-command");
    assert_eq!(asked[0].1["threadId"], "tide-thread");
    assert!(calls(&runtime, "orchestration.getTurnItem").is_empty());

    // It says why it does not come, and "Retry" asks for it once more.
    let refused = |reason: &str, message: &str| Refusal {
        tag: "PeerLinkThreadReadError".to_owned(),
        text: json!({"reason": reason, "label": "Tide", "message": message}).to_string(),
    };
    let (number, answer) = (
        asked[0].0,
        Err(refused("unreachable", "Tide did not answer.")),
    );
    heard(&mut runtime, Event::Answered { number, answer });
    let why = "Couldn't load output: Tide did not answer.";
    assert!(says(&runtime, why));
    assert_eq!(calls(&runtime, "peerLinks.threadItem").len(), 1);
    let retry = named(&runtime, "Retry loading output");
    press(&mut runtime, &retry);
    let asked = calls(&runtime, "peerLinks.threadItem");
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].1["itemId"], "far-command");
    // Its link may have been revoked there: no second try brings it, as in the web app.
    let words = "Tide refused the read. Link it again.";
    let (number, answer) = (asked[1].0, Err(refused("rejected", words)));
    heard(&mut runtime, Event::Answered { number, answer });
    assert!(says(&runtime, &format!("Couldn't load output: {words}")));
    assert!(!says(&runtime, "Retry loading output"));
}

#[test]
fn earlier_turns_that_do_not_come_say_why_and_are_asked_for_by_a_press_where_that_can_help() {
    let method = "peerLinks.threadHistoryPage";
    let told = |tag: &str, text: String| {
        let (mut runtime, number) = opened();
        streamed(&mut runtime, number, News::Values(vec![snapshot()]));
        if calls(&runtime, method).is_empty() {
            let path = named(&runtime, "Load earlier turns");
            press(&mut runtime, &path);
        }
        let asked = calls(&runtime, method);
        let refusal = Refusal {
            tag: tag.to_owned(),
            text,
        };
        let (number, answer) = (asked[asked.len() - 1].0, Err(refusal));
        heard(&mut runtime, Event::Answered { number, answer });
        runtime
    };
    let of = |reason: &str, message: &str| {
        let text = json!({"reason": reason, "label": "Tide", "message": message});
        told("PeerLinkThreadReadError", text.to_string())
    };
    let offers = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.label.as_deref() == Some("Retry loading earlier turns"))
    };
    // The link has to be made anew, or the server updated: asking again would say the same.
    let runtime = of("rejected", "Tide refused the read. Link it again.");
    let why = "Couldn't load earlier turns: Tide refused the read. Link it again.";
    assert!(says(&runtime, why) && !offers(&runtime));
    let runtime = told("", format!("Unknown request tag: {method}"));
    let why = "Couldn't load earlier turns: This server may need an update before it can read \
               linked threads.";
    assert!(says(&runtime, why) && !offers(&runtime));

    let mut runtime = of("unreachable", "Tide did not answer.");
    let asked = calls(&runtime, method);
    let why = "Couldn't load earlier turns: Tide did not answer.";
    assert!(says(&runtime, why));
    assert_eq!(calls(&runtime, method).len(), asked.len(), "not by itself");
    let retry = named(&runtime, "Retry loading earlier turns");
    press(&mut runtime, &retry);
    assert_eq!(calls(&runtime, method).len(), asked.len() + 1);
    assert!(says(&runtime, why), "until the answer");
}

/// Its machine went away: "Try again" reads the thread anew, and with it what had failed in it.
#[test]
fn what_failed_is_asked_for_again_when_the_linked_thread_is_read_again() {
    let refusal = |tag: &str, text: &str| Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    };
    let (mut runtime, number) = opened();
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    let line = named_beginning(&runtime, "Running cat", true);
    press(&mut runtime, &line);
    let command = named_beginning(&runtime, "Ran command", false);
    press(&mut runtime, &command);
    // Lost before this connection: once more by itself, and only once.
    for count in [1, 2] {
        let asked = calls(&runtime, "peerLinks.threadItem");
        assert_eq!(asked.len(), count);
        let answer = Err(refusal(NOT_REACHED, "The connection broke."));
        let number = asked[count - 1].0;
        heard(&mut runtime, Event::Answered { number, answer });
    }
    assert_eq!(calls(&runtime, "peerLinks.threadItem").len(), 2);
    assert!(says(
        &runtime,
        "Couldn't load output: The connection broke."
    ));

    let broke = refusal(
        "PeerLinkThreadReadError",
        r#"{"reason":"unreachable","label":"Tide","message":"Tide did not answer."}"#,
    );
    streamed(&mut runtime, number, News::Ended(Some(broke)));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.retry_linked("env-tide", "tide-thread");
    });
    settle(&mut runtime);
    let (again, _) = follows(&runtime).last().expect("a stream").clone();
    assert_ne!(again, number);
    assert_eq!(calls(&runtime, "peerLinks.threadItem").len(), 2);
    streamed(&mut runtime, again, News::Values(vec![snapshot()]));
    assert_eq!(calls(&runtime, "peerLinks.threadItem").len(), 3);
}

/// The messages `first` to `first + count - 1`, as the other machine lists them.
fn readings(first: i64, count: i64) -> Vec<Value> {
    let one = |n: i64| {
        let words = json!({"text": format!("Reading number {n}.")});
        item(&format!("reading-{n}"), "assistant_message", 100 + n, words)
    };
    (first..first + count).map(one).collect()
}

/// How far down the window the text that says so starts.
fn top_of(runtime: &Runtime<App>, words: &str) -> f32 {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| {
        let text = one.text.as_deref();
        text.is_some_and(|text| text.contains(words))
    });
    found.unwrap_or_else(|| panic!("no {words}")).rect[1]
}

fn frames(runtime: &mut Runtime<App>) {
    for _ in 0..120 {
        runtime.frame(FRAME);
    }
    settle(runtime);
}

#[test]
fn a_linked_thread_keeps_its_place_as_an_earlier_page_comes() {
    let (mut runtime, number) = opened();
    let mut snapshot = snapshot();
    let items = readings(20, 40);
    let visible: Vec<Value> = items.iter().map(listed).collect();
    snapshot["projection"]["turnItems"] = items.into();
    snapshot["projection"]["visibleTurnItems"] = visible.into();
    streamed(&mut runtime, number, News::Values(vec![snapshot]));
    frames(&mut runtime);
    let (x, y) = runtime.find("linked-timeline").expect("the thread");
    runtime.wheel(x, y, 100_000.0);
    frames(&mut runtime);
    let asked = calls(&runtime, "peerLinks.threadHistoryPage");
    assert_eq!(asked.len(), 1);
    let before = top_of(&runtime, "Reading number 20.");
    let older: Vec<Value> = readings(0, 20).iter().map(listed).collect();
    let page = json!({"items": older, "nextCursor": "further", "hasMoreHistory": true,
        "snapshotSequence": 7});
    heard(
        &mut runtime,
        Event::Answered {
            number: asked[0].0,
            answer: Ok(page),
        },
    );
    frames(&mut runtime);
    let after = top_of(&runtime, "Reading number 20.");
    assert!((after - before).abs() < 1.0, "{before} {after}");
    assert_eq!(calls(&runtime, "peerLinks.threadHistoryPage").len(), 1);
}

/// It goes to a tab, and back to the side panel.
#[test]
fn a_linked_thread_keeps_its_place_in_a_tab_and_back() {
    let (mut runtime, number) = opened();
    let mut snapshot = snapshot();
    let items = readings(20, 60);
    let visible: Vec<Value> = items.iter().map(listed).collect();
    snapshot["projection"]["turnItems"] = items.into();
    snapshot["projection"]["visibleTurnItems"] = visible.into();
    streamed(&mut runtime, number, News::Values(vec![snapshot]));
    frames(&mut runtime);
    let (x, y) = runtime.find("linked-timeline").expect("the thread");
    runtime.wheel(x, y, 700.0);
    frames(&mut runtime);
    // The first that is whole in sight, and how far it is from the top.
    let first = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let here = |key: &str| {
            all.iter()
                .find(|one| !one.exiting && one.key.as_deref() == Some(key))
        };
        let edge = here("linked-timeline").expect("the thread").rect[1];
        let read = all.iter().filter(|one| !one.exiting && one.rect[1] >= edge);
        let read = read.filter(|one| {
            one.text
                .as_deref()
                .is_some_and(|text| text.starts_with("Reading number"))
        });
        let read = read
            .min_by(|a, b| a.rect[1].total_cmp(&b.rect[1]))
            .expect("a reading");
        (read.text.clone().unwrap_or_default(), read.rect[1] - edge)
    };
    let (read, before) = first(&runtime);
    assert!(!read.contains("79"), "{read}");
    for way in ["to-tab", "to-panel", "to-tab"] {
        let found = { runtime.elements().into_iter() }
            .find(|one| !one.exiting && one.key.as_deref() == Some(way));
        let [x, y, wide, high] = found.expect(way).rect;
        let (x, y) = (x + wide / 2.0, y + high / 2.0);
        runtime.pointer_move(x, y);
        runtime.frame(FRAME);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        frames(&mut runtime);
        let (now, after) = first(&runtime);
        assert_eq!(now, read, "{way}");
        assert!(
            (after - before).abs() < 1.5,
            "{way}: {before} became {after}"
        );
    }
}

/// An answer longer than the window, in the middle of which somebody reads.
#[test]
fn what_is_read_in_a_linked_thread_stays_when_the_width_changes() {
    let (mut runtime, number) = opened();
    let words = "High water comes an hour later every day, and the ferry with it. ";
    let parts = (1..=40).map(|n| format!("Mark {n}. {}", words.repeat(3)));
    let text = parts.collect::<Vec<_>>().join("\n\n");
    let items = vec![item("long", "assistant_message", 2, json!({"text": text}))];
    let mut snapshot = snapshot();
    let visible: Vec<Value> = items.iter().map(listed).collect();
    snapshot["projection"]["turnItems"] = items.into();
    snapshot["projection"]["visibleTurnItems"] = visible.into();
    streamed(&mut runtime, number, News::Values(vec![snapshot]));
    frames(&mut runtime);
    let timeline = |runtime: &Runtime<App>| {
        let all = runtime.elements().into_iter();
        let mut all = all.filter(|one| !one.exiting);
        let found = all.find(|one| one.key.as_deref() == Some("linked-timeline"));
        found.expect("the thread").rect
    };
    let first = |runtime: &Runtime<App>| {
        let edge = timeline(runtime)[1];
        runtime.elements().into_iter().find_map(|one| {
            let mark = one.text.as_deref()?.split_once(". ")?.0.to_owned();
            let across = one.rect[1] < edge - 15.0 && one.rect[1] + one.rect[3] > edge + 15.0;
            (across && mark.starts_with("Mark ")).then_some(mark + ". ")
        })
    };
    let (x, y) = runtime.find("linked-timeline").expect("the thread");
    runtime.wheel(x, y, 1_000.0);
    frames(&mut runtime);
    for _ in 0..40 {
        if first(&runtime).is_some() {
            break;
        }
        runtime.wheel(x, y, 20.0);
        frames(&mut runtime);
    }
    let read = first(&runtime).expect("a paragraph across the edge");
    let (before, [_, _, wide, _]) = (top_of(&runtime, &read), timeline(&runtime));
    let other = |runtime: &mut Runtime<App>, by: f32| {
        let (width, height) = (runtime.viewport().0 + by, runtime.viewport().1);
        runtime.set_viewport((width, height), 1.0);
        runtime.frame(FRAME);
    };
    for by in [-120.0, 120.0] {
        other(&mut runtime, by);
        assert_eq!((timeline(&runtime)[2] - wide).abs() > 10.0, by < 0.0);
        let soon = top_of(&runtime, &read);
        frames(&mut runtime);
        let after = top_of(&runtime, &read);
        for now in [soon, after] {
            assert!((now - before).abs() < 1.0, "{read}{before} became {now}");
        }
    }
}

/// So long that its first row is far out of sight, with a page before it.
fn long() -> News {
    let mut snapshot = snapshot();
    let items = readings(20, 300);
    let visible: Vec<Value> = items.iter().map(listed).collect();
    snapshot["projection"]["turnItems"] = items.into();
    snapshot["projection"]["visibleTurnItems"] = visible.into();
    News::Values(vec![snapshot])
}

/// Opened with [`long`], and the clock goes on.
fn opened_long() -> (Runtime<App>, u64) {
    let (mut runtime, number) =
        opened_in(crate::scene_timed("subagent-panel-linked", crate::goes_on));
    streamed(&mut runtime, number, long());
    frames(&mut runtime);
    assert_eq!(pages(&runtime), 0, "nothing is asked for at rest");
    (runtime, number)
}

fn pages(runtime: &Runtime<App>) -> usize {
    calls(runtime, "peerLinks.threadHistoryPage").len()
}

/// So many turns of a wheel that turns 60 times a second.
fn wheels(runtime: &mut Runtime<App>, turns: usize) {
    let (x, y) = runtime.find("linked-timeline").expect("the thread");
    for _ in 0..turns {
        runtime.wheel(x, y, 120.0);
        crate::later(FRAME);
        runtime.frame(FRAME);
    }
}

#[test]
fn a_linked_thread_is_asked_for_further_ahead_the_faster_the_scroll() {
    let (mut runtime, _) = opened_long();
    let elements = runtime.elements();
    let window = { elements.iter() }
        .find(|one| one.key.as_deref() == Some("linked-timeline"))
        .expect("the thread")
        .rect;
    let asks = (0..400).any(|_| {
        wheels(&mut runtime, 1);
        pages(&runtime) > 0
    });
    assert!(asks);
    let there = |runtime: &Runtime<App>| {
        runtime.elements().iter().any(|one| {
            let text = one.text.as_deref();
            text.is_some_and(|text| text.contains("Reading number 20.")) && one.rect[1] > window[1]
        })
    };
    let mut left = 0.0;
    while !there(&runtime) && left < 50_000.0 {
        wheels(&mut runtime, 1);
        left += 120.0;
    }
    // At rest it would be 1.25 windows.
    assert!(left > window[3] * 1.25 + 1_000.0, "only {left} points");
    assert_eq!(pages(&runtime), 1);
}

#[test]
fn a_linked_thread_whose_stream_starts_again_asks_for_nothing_until_it_is_there() {
    let (mut runtime, number) = opened_long();
    streamed(&mut runtime, number, News::Again);
    let drawn = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.linked_revision()
    };
    let before = drawn(&runtime);
    wheels(&mut runtime, 400);
    assert_eq!(pages(&runtime), 0);
    assert_eq!(drawn(&runtime), before, "no rows are made anew for it");
    streamed(&mut runtime, number, long());
    frames(&mut runtime);
    wheels(&mut runtime, 1);
    assert_eq!(pages(&runtime), 1);
}

#[test]
fn a_linked_thread_asks_for_nothing_without_a_connection() {
    use talia_native_client::connection::State;
    let (mut runtime, _) = opened_long();
    let connection = |runtime: &mut Runtime<App>, to: State| {
        runtime.update(|app, _| app.main_mut().expect("the main screen").view.connection = to);
        settle(runtime);
    };
    connection(&mut runtime, State::Connecting { failures: 1 });
    wheels(&mut runtime, 400);
    assert_eq!(pages(&runtime), 0);
    assert!(!says(&runtime, "could not be loaded"));
    connection(&mut runtime, State::Connected { failures: 0 });
    let (x, y) = runtime.find("linked-timeline").expect("the thread");
    runtime.wheel(x, y, -240.0);
    frames(&mut runtime);
    wheels(&mut runtime, 1);
    assert_eq!(pages(&runtime), 1);
}

/// The steps of a finished turn are one line, so no row tells that a page of them has come.
#[test]
fn a_long_turn_of_a_linked_thread_loads_on_by_itself() {
    let (mut runtime, number) = opened();
    let steps = |from: i64| -> Vec<Value> {
        let step = |n: i64| {
            let input = json!({"input": format!("make month-{n}")});
            item(&format!("step-{n}"), "command_execution", 100 + n, input)
        };
        (from..from + 60).map(step).collect()
    };
    let words = json!({"text": "All tables are drawn."});
    let mut items = steps(120);
    items.push(item("drawn", "assistant_message", 900, words));
    let visible: Vec<Value> = items.iter().map(listed).collect();
    let mut snapshot = snapshot();
    snapshot["projection"]["runs"][0]["status"] = "completed".into();
    snapshot["projection"]["turnItems"] = items.into();
    snapshot["projection"]["visibleTurnItems"] = visible.into();
    streamed(&mut runtime, number, News::Values(vec![snapshot]));
    frames(&mut runtime);
    let method = "peerLinks.threadHistoryPage";
    assert_eq!(calls(&runtime, method).len(), 1);
    assert!(!says(&runtime, "make month-120"), "the turn is one line");
    for (page, from, next) in [(1, 60, json!("further")), (2, 0, Value::Null)] {
        let asked = calls(&runtime, method);
        assert_eq!(asked.len(), page);
        assert!(says(&runtime, "Loading earlier turns…"));
        let older: Vec<Value> = steps(from).iter().map(listed).collect();
        let more = next.is_string();
        let answer = json!({"items": older, "nextCursor": next, "hasMoreHistory": more,
            "snapshotSequence": 7});
        let number = asked[page - 1].0;
        let answer = Ok(answer);
        heard(&mut runtime, Event::Answered { number, answer });
        frames(&mut runtime);
    }
    let asked = calls(&runtime, method);
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].1["cursor"], "further");
    assert!(says(&runtime, "All tables are drawn."));
}

/// The line of what a turn does right now, or the step in it, by its words.
fn named_beginning(runtime: &Runtime<App>, beginning: &str, line: bool) -> String {
    let elements = runtime.elements();
    let found = elements.iter().find(|one| {
        let text = one.text.as_deref();
        one.path.contains("group:") == line
            && text.is_some_and(|text| text.starts_with(beginning) || text.contains("december"))
    });
    found.expect(beginning).path.clone()
}

#[test]
fn what_cannot_be_read_is_said_as_the_web_app_says_it() {
    let (mut runtime, number) = opened();
    let refused = |reason: &str| Refusal {
        tag: "PeerLinkThreadReadError".to_owned(),
        text: json!({"reason": reason, "label": "Tide", "message": "Tide did not answer."})
            .to_string(),
    };
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    streamed(
        &mut runtime,
        number,
        News::Ended(Some(refused("unreachable"))),
    );
    assert!(says(&runtime, "Tide is not answering"));
    assert!(says(&runtime, "Showing what was read before."));
    assert!(says(&runtime, "High water is at four."));
    let before = follows(&runtime).len();
    let path = named(&runtime, "Try again");
    press(&mut runtime, &path);
    runtime.frame(FRAME);
    let again = follows(&runtime);
    assert_eq!(again.len(), before + 1);

    let (number, _) = again[again.len() - 1].clone();
    streamed(
        &mut runtime,
        number,
        News::Ended(Some(refused("unknown_link"))),
    );
    assert!(says(&runtime, "is no longer linked to Tide"));
    let elements = runtime.elements();
    let again = elements
        .iter()
        .any(|one| one.label.as_deref() == Some("Try again"));
    assert!(!again, "a link that is gone does not come back by asking");
}

fn revision(runtime: &mut Runtime<App>) -> u64 {
    let mut revision = 0;
    runtime.update(|app, _| {
        revision = app.main_mut().expect("the main screen").linked_revision();
    });
    revision
}

/// Every label and text on the screen.
fn words(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements().into_iter();
    elements
        .flat_map(|one| [one.label, one.text.map(|text| text.to_string())])
        .flatten()
        .collect()
}

#[test]
fn an_open_step_leads_nowhere_on_this_server() {
    let (mut runtime, number) = opened();
    let items = [
        item(
            "far-edit",
            "file_change",
            2,
            json!({"fileName": "/srv/tide/tables/signal.rs", "diffStr": "@@ -1 +1 @@\n-a\n+b\n",
                "additions": 1, "deletions": 1}),
        ),
        item(
            "far-command",
            "command_execution",
            3,
            json!({"input": "cat /srv/tide/tables/december.txt"}),
        ),
    ];
    let visible: Vec<Value> = items.iter().map(listed).collect();
    let snapshot = json!({"kind": "snapshot", "snapshotSequence": 7, "hasMoreHistory": false,
    "projection": {
        "thread": {"id": "tide-thread", "title": "Tides of December"},
        "runs": [{"id": "far-run", "status": "running"}],
        "turnItems": items, "visibleTurnItems": visible,
    }});
    streamed(&mut runtime, number, News::Values(vec![snapshot]));
    let before = revision(&mut runtime);
    streamed(&mut runtime, number, News::Values(Vec::new()));
    assert_eq!(
        revision(&mut runtime),
        before,
        "nothing changed in its rows"
    );

    // The window has asked for pictures of its own by now, such as a project's icon.
    let asked_before = calls(&runtime, "assets.createUrl");
    // The newest step of a running turn stands for those before it, and opens to them.
    for (row, last) in [
        ("Running cat", false),
        ("signal.rs", false),
        ("december", true),
    ] {
        let elements = runtime.elements();
        let has = |one: &&rune::ElementInfo| {
            let text = one.text.as_deref();
            text.is_some_and(|text| text.contains(row))
        };
        let found = match last {
            true => elements.iter().rev().find(has),
            false => elements.iter().find(has),
        };
        let path = found.map(|found| found.path.clone());
        let path = path.unwrap_or_else(|| panic!("no {row} in {:?}", words(&runtime)));
        press(&mut runtime, &path);
    }
    // The second step's whole item says it has a picture, which is on the other machine.
    let asked = calls(&runtime, "peerLinks.threadItem");
    assert_eq!(asked.len(), 2, "both steps are open");
    for (number, payload) in &asked {
        // Only a tool's answer holds pictures.
        let whole = match payload["itemId"].as_str() {
            Some("far-edit") => json!({"item": {"type": "file_change", "status": "completed",
                "fileName": "/srv/tide/tables/signal.rs", "diffStr": "@@ -1 +1 @@\n-a\n+b\n"}}),
            _ => json!({"item": {"type": "dynamic_tool", "status": "completed",
                "output": {"content": [
                    {"type": "text", "text": "/srv/tide/notes.md\n![tide](/srv/tide/tide.png)"},
                    {"type": "image", "data": "AA==", "mimeType": "image/png"}]}}}),
        };
        heard(
            &mut runtime,
            Event::Answered {
                number: *number,
                answer: Ok(whole),
            },
        );
    }
    assert!(says(&runtime, "/srv/tide/notes.md"));
    let on_screen = words(&runtime);
    // No tile waits for a picture that nothing here asks for.
    assert!(!says(&runtime, "Loading image"));
    for offered in ["Open diff", "Open file", "Open chat", "Open subagent"] {
        assert!(!on_screen.iter().any(|one| one == offered), "{offered}");
    }
    for method in [
        "orchestration.getTurnItem",
        "orchestration.getTurnDiff",
        "orchestration.getFullThreadDiff",
        "projects.readFile",
    ] {
        assert!(calls(&runtime, method).is_empty(), "{method}");
    }
    let pictures = calls(&runtime, "assets.createUrl");
    assert_eq!(pictures, asked_before, "nothing of the other machine's");
}

#[test]
fn connect_to_interact_says_how_far_it_is() {
    let (mut runtime, number) = opened();
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    let connect = |runtime: &mut Runtime<App>| {
        let path = named(runtime, "Connect to interact");
        press(runtime, &path);
        let asked = calls(runtime, "peerLinks.pairClient");
        let (number, payload) = asked.last().expect("asked for a pairing").clone();
        assert_eq!(payload["environmentId"], "env-tide");
        number
    };
    let answered = |runtime: &mut Runtime<App>, number, answer| {
        heard(runtime, Event::Answered { number, answer });
    };
    let asked = connect(&mut runtime);
    assert!(says(&runtime, "Connecting to Tide…"));
    let no_address = json!({"type": "credential", "environmentId": "env-tide", "label": "Tide",
        "urls": [], "credential": "ABCDEFGH2345", "expiresAt": "2026-12-21T12:00:00.000Z"});
    answered(&mut runtime, asked, Ok(no_address));
    until(&mut runtime, "the end of the attempt", |runtime| {
        says(runtime, "Tide is not reachable from this device")
    });
    assert!(says(&runtime, "High water is at four."), "still read here");

    // A session that may not ask for one pairs by hand: the form opens at once, as in the web
    // app.
    let asked = connect(&mut runtime);
    let refused = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "access:write is required".to_owned(),
    };
    answered(&mut runtime, asked, Err(refused));
    until(&mut runtime, "the form", |runtime| {
        runtime.find("link").is_some()
    });
}

/// Nobody was asked who is there, and no form came by itself: the person reads why first.
#[test]
fn over_an_unencrypted_way_the_person_pairs_by_hand_and_reads_why() {
    let (mut runtime, number) = opened();
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    let button = named(&runtime, "Connect to interact");
    press(&mut runtime, &button);
    let asked = calls(&runtime, "peerLinks.pairClient");
    let number = asked.last().expect("asked for a pairing").0;
    let answer = Ok(
        json!({"type": "unsupported", "environmentId": "attic", "label": "Tide",
        "urls": [], "reason": "refused"}),
    );
    heard(&mut runtime, Event::OfferWithheld);
    heard(&mut runtime, Event::Answered { number, answer });
    until(&mut runtime, "why", |runtime| {
        says(
            runtime,
            "only while you are connected over Talia Connect, HTTPS or SSH",
        )
    });
    assert!(says(&runtime, "Tide needs a pairing code"));
    assert!(runtime.find("link").is_none());
    let enter = named(&runtime, "Enter code");
    press(&mut runtime, &enter);
    assert!(runtime.find("link").is_some());
    assert!(says(&runtime, "the code of Tide"));
}

/// "Enter code" is for the machine that has the thread: the page says which, and another server
/// gets no place and no code.
#[test]
fn a_code_entered_by_hand_is_for_the_machine_of_the_thread() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (_other, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        let link = server.new_pairing_url(&session).await;
        (server, link)
    });

    let (mut runtime, number) = opened();
    streamed(&mut runtime, number, News::Values(vec![snapshot()]));
    let button = named(&runtime, "Connect to interact");
    press(&mut runtime, &button);
    let asked = calls(&runtime, "peerLinks.pairClient");
    let (number, _) = asked.last().expect("asked for a pairing").clone();
    let refused = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "access:write is required".to_owned(),
    };
    heard(
        &mut runtime,
        Event::Answered {
            number,
            answer: Err(refused),
        },
    );
    until(&mut runtime, "the form", |runtime| {
        runtime.find("link").is_some()
    });
    runtime.update(move |app, _| {
        let Screen::Pairing(form) = &mut app.screen else {
            panic!("not the pairing screen");
        };
        form.link = TextEdit::new(link);
    });
    runtime.click("connect");
    // A scene is not woken: the answer is looked for.
    let asked = Instant::now();
    while !says(
        &runtime,
        "a different machine. Add it as its own environment",
    ) {
        assert!(asked.elapsed() < Duration::from_secs(60), "not refused");
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        runtime.frame(FRAME);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(says(&runtime, "the code of Tide"));
}

/// Two real servers, "Desk" linked to "Tower", and the app paired with "Desk" only. Tower's
/// thread "far" has one question and its answer.
struct Two {
    tokio: tokio::runtime::Runtime,
    here: Home,
    _there: Home,
    from: Server,
    to: Server,
    desk: String,
    tower: String,
    /// Where the app pairs with "Desk", and a code of "Desk" that is not used.
    link: String,
    spare: String,
}

fn two() -> Two {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (here, there) = (Home::new(), Home::new());
    crate::handoff::named(&here, "Desk");
    crate::handoff::named(&there, "Tower");
    let (from, to, desk, tower, link, spare) = tokio.block_on(async {
        let from = Server::start(&here, 0).await;
        let to = Server::start(&there, 0).await;
        let mine = from.pair().await;
        let theirs = to.pair().await;
        from.create_project(&here, &mine).await;
        from.create_thread(&mine, "one", "The lamp").await;
        to.create_project(&there, &theirs).await;
        to.create_thread(&theirs, "far", "Tide tables").await;
        let message = json!({
            "type": "message.dispatch", "commandId": "command-ask",
            "createdBy": "user", "creationSource": "web",
            "threadId": "far", "messageId": "command-ask",
            "text": "When is high water?", "attachments": [],
            "dispatchMode": {"type": "start_immediately"},
        });
        call(&theirs, "orchestration.dispatchCommand", &message).await;
        let code = to.new_pairing_url(&theirs).await;
        let (_, code) = code.split_once("#token=").expect("a code");
        let body = json!({"url": to.origin, "pairingCode": code, "access": "full-access"});
        call(&mine, "peerLinks.link", &body).await;
        let desk = environment(&from.origin).await.expect("this server");
        let tower = environment(&to.origin).await.expect("the other server");
        let link = from.new_pairing_url(&mine).await;
        let spare = from.new_pairing_url(&mine).await;
        (
            from,
            to,
            desk.environment_id,
            tower.environment_id,
            link,
            spare,
        )
    });
    Two {
        tokio,
        here,
        _there: there,
        from,
        to,
        desk,
        tower,
        link,
        spare,
    }
}

impl Two {
    fn store(&self) -> Store {
        Store::in_home(&self.here.path().join("home"))
    }

    /// The app on "Desk", with its thread open.
    fn app(&self) -> Runtime<App> {
        let host = host_with(self.store(), now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime.click("link");
        enter(&mut runtime, &self.link);
        until(&mut runtime, "the thread here", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.thread().is_some())
        });
        runtime
    }

    /// Reads Tower's thread through "Desk".
    fn read(&self, runtime: &mut Runtime<App>) {
        let at = self.tower.clone();
        runtime.update(move |app, _| {
            let main = app.main_mut().expect("the screen");
            main.open_linked_thread(&at, "far", "Tower", None);
        });
        until(runtime, "the thread over there", |runtime| {
            says(runtime, "You said: When is high water?")
        });
        assert!(says(runtime, "On Tower via Desk"));
    }
}

fn connect_now(runtime: &mut Runtime<App>) {
    let button = named(runtime, "Connect to interact");
    runtime.click(&button);
}

fn follow(runtime: &mut Runtime<App>, link: String) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.follow_link(&link, false);
    });
}

#[test]
fn a_thread_of_a_linked_server_is_read_and_then_joined() {
    let two = two();
    // A code goes only to the machine it is meant for.
    let spare = Pairing::parse(&two.spare).expect("a link");
    assert!(pair_blocking_expecting(&spare, &two.tower).is_err());
    assert!(pair_blocking_expecting(&spare, &two.desk).is_ok());

    let mut runtime = two.app();
    two.read(&mut runtime);
    connect_now(&mut runtime);
    until(&mut runtime, "the thread on its own machine", |runtime| {
        let open = runtime.state.main().and_then(|main| main.thread_id());
        open == Some("far")
            && says(runtime, "Connected to Tower")
            && says(runtime, "You said: When is high water?")
    });
    // The server one came from goes on beside it.
    assert!(runtime.state.machines.parked(&two.desk).is_some());

    // A link back to a thread of it opens there.
    follow(&mut runtime, format!("t3-thread://v2/{}/one", two.desk));
    until(&mut runtime, "the thread of this server", |runtime| {
        let open = runtime.state.main().and_then(|main| main.thread_id());
        open == Some("one") && runtime.state.machines.parked(&two.tower).is_some()
    });
    two.tokio.block_on(async {
        two.from.kill().await;
        two.to.kill().await;
    });
}

/// The code that a linked server gets for the app gives a session for this device's key alone. The
/// server that was paired before keeps what it has.
#[test]
fn a_machine_that_a_linked_server_offers_is_paired_with_this_devices_key() {
    let two = two();
    let mut runtime = two.app();
    let token = |id: &str| {
        let opened = two.store().open(id)?;
        Some(token_of(&opened.expect("its token")))
    };
    until(&mut runtime, "Desk saved", |_| token(&two.desk).is_some());
    let desk = token(&two.desk);
    let stage = crate::connect::Stage::new();
    let account = stage.account_in(two.store());
    runtime.state.use_connect(account);
    two.read(&mut runtime);
    connect_now(&mut runtime);
    until(&mut runtime, "the thread on its own machine", |runtime| {
        let open = runtime.state.main().and_then(|main| main.thread_id());
        open == Some("far") && says(runtime, "Connected to Tower")
    });
    until(&mut runtime, "Tower saved", |_| token(&two.tower).is_some());
    let tower = token(&two.tower).expect("it is saved");
    assert!(tower.starts_with("DPoP "), "it is a plain one");
    assert_eq!(token(&two.desk), desk);
    assert!(!desk.expect("it is saved").starts_with("DPoP"));
}

#[test]
fn a_machine_saved_with_another_address_keeps_it_until_asked() {
    let two = two();
    let mut runtime = two.app();
    let old = "http://127.0.0.1:1";
    let saved = Session {
        origin: old.to_owned(),
        environment_id: two.tower.clone(),
        label: "Tower".to_owned(),
        token: "old".into(),
    };
    two.store().save(&saved).expect("saved");
    two.read(&mut runtime);
    connect_now(&mut runtime);
    until(&mut runtime, "the question", |runtime| {
        says(runtime, "Replace the address")
    });
    let machines = two.store().machines();
    let tower = machines
        .iter()
        .find(|one| one.environment_id == two.tower)
        .expect("Tower");
    assert_eq!(tower.origin, old);
}

#[test]
fn one_who_left_the_tab_is_not_moved_and_the_machine_is_connected() {
    let two = two();
    let mut runtime = two.app();
    two.read(&mut runtime);
    connect_now(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.open_surface(Surface::Subagents);
    });
    until(&mut runtime, "the other machine", |runtime| {
        runtime.state.machines.parked(&two.tower).is_some()
    });
    let open = runtime.state.main().and_then(|main| main.thread_id());
    assert_eq!(open, Some("one"));
}

#[test]
fn one_who_opened_a_page_over_the_thread_stays_on_it() {
    let two = two();
    let mut runtime = two.app();
    two.read(&mut runtime);
    connect_now(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.open_page(Page::Pulls);
    });
    until(&mut runtime, "the other machine", |runtime| {
        runtime.state.machines.parked(&two.tower).is_some()
    });
    let main = runtime.state.main().expect("the screen");
    assert_eq!(main.page(), Some(Page::Pulls));
}

#[test]
fn one_on_the_pairing_screen_stays_there_and_the_machine_is_connected() {
    let two = two();
    let mut runtime = two.app();
    two.read(&mut runtime);
    connect_now(&mut runtime);
    runtime.update(|app, _| app.add_machine());
    until(&mut runtime, "the other machine", |runtime| {
        runtime.state.machines.parked(&two.tower).is_some()
    });
    assert!(runtime.state.main().is_none());
    assert!(runtime.state.machines.parked(&two.desk).is_some());
}

#[test]
fn whether_to_replace_an_address_is_not_asked_over_something_else() {
    let two = two();
    let mut runtime = two.app();
    let saved = Session {
        origin: "http://127.0.0.1:1".to_owned(),
        environment_id: two.tower.clone(),
        label: "Tower".to_owned(),
        token: "old".into(),
    };
    two.store().save(&saved).expect("saved");
    two.read(&mut runtime);
    connect_now(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.open_surface(Surface::Subagents);
    });
    until(&mut runtime, "what it ended with", |runtime| {
        says(runtime, "saved here with another address")
    });
    assert!(runtime.state.main().is_some());
    let machines = two.store().machines();
    let tower = { machines.iter() }.find(|one| one.environment_id == two.tower);
    assert_eq!(tower.expect("Tower").origin, saved.origin);
}

#[test]
fn a_link_to_a_thread_of_a_linked_machine_opens_it() {
    let mut runtime = scene("subagent-panel-linked");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.follow_link("t3-thread://v2/env-tide/tide-thread", false);
    });
    settle(&mut runtime);
    let asked = calls(&runtime, "peerLinks.names");
    let (number, _) = asked
        .last()
        .expect("asked which machines are linked")
        .clone();
    let names = json!({"links": [{"environmentId": "env-tide", "label": "Tide"}]});
    heard(
        &mut runtime,
        Event::Answered {
            number,
            answer: Ok(names),
        },
    );
    assert_eq!(follows(&runtime).len(), 1);
    assert!(says(&runtime, "Reading from Tide…"));
}

#[test]
fn a_link_that_nothing_reaches_is_said_so() {
    let mut runtime = scene("subagent-panel-linked");
    follow(&mut runtime, "t3-thread://v2/env-nowhere/lost".to_owned());
    settle(&mut runtime);
    let asked = calls(&runtime, "peerLinks.names");
    let (number, _) = asked
        .last()
        .expect("asked which machines are linked")
        .clone();
    heard(
        &mut runtime,
        Event::Answered {
            number,
            answer: Ok(json!({"links": []})),
        },
    );
    assert!(says(&runtime, "that machine is not connected"));
}

#[test]
fn a_thread_that_moved_to_a_linked_machine_is_followed_and_paired_with_by_itself() {
    let mut runtime = scene("handoff-moved");
    settle(&mut runtime);
    until(&mut runtime, "the pairing asked for", |runtime| {
        !calls(runtime, "peerLinks.pairClient").is_empty()
    });
    assert_eq!(follows(&runtime).len(), 1);
    assert!(says(&runtime, "Connecting to "));
    let (number, _) = calls(&runtime, "peerLinks.pairClient")[0].clone();
    let refused = Refusal {
        tag: "EnvironmentAuthorizationError".to_owned(),
        text: "access:write is required".to_owned(),
    };
    heard(
        &mut runtime,
        Event::Answered {
            number,
            answer: Err(refused),
        },
    );
    until(&mut runtime, "what it ended with", |runtime| {
        says(runtime, "needs a pairing code")
    });
    // Nobody pressed, so the form does not open over the person.
    assert!(runtime.find("link").is_none());
}

/// The other machine is not paired with: closing the tab in front of the copy opens nothing, and
/// choosing the copy still goes after the thread.
#[test]
fn a_moved_thread_in_front_for_a_closed_tab_is_followed_once_it_is_chosen() {
    let (away, moved) = {
        let runtime = scene("handoff-moved");
        let main = runtime.state.main().expect("the main screen");
        let row = main.thread_id().and_then(|id| main.view.shell.thread(id));
        let row = Arc::clone(row.expect("the thread that moved"));
        (row.id.clone(), row)
    };
    let mut runtime = scene("tools");
    let turn = |runtime: &mut Runtime<App>| {
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        settle(runtime);
    };
    // Its move is not heard of before another thread is in front.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_thread(&away);
        main.open_to_side("t4");
        let shell = Arc::make_mut(&mut main.view.shell);
        for one in &mut shell.threads {
            if one.id == away {
                *one = Arc::clone(&moved);
            }
        }
    });
    turn(&mut runtime);
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").close_shown_tab();
    });
    turn(&mut runtime);
    let open = runtime.state.main().and_then(|main| main.thread_id());
    assert_eq!(open, Some(&*away));
    assert_eq!(follows(&runtime).len(), 0);

    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").open_thread(&away);
    });
    turn(&mut runtime);
    assert_eq!(follows(&runtime).len(), 1);
}

/// What an agent of another machine writes glides up to its end as here, and a wheel that goes up
/// ends that.
#[test]
fn what_is_written_in_a_linked_thread_glides() {
    let (mut runtime, number) = opened_long();
    let mut said = readings(20, 40);
    let mut ordinal = 400;
    let mut says = |runtime: &mut Runtime<App>, id: &str, text: &str| {
        ordinal += 1;
        let words = json!({"text": text, "streaming": true});
        said.push(item(id, "assistant_message", ordinal, words));
        let visible: Vec<Value> = said.iter().map(listed).collect();
        let mut snapshot = snapshot();
        snapshot["snapshotSequence"] = ordinal.into();
        snapshot["projection"]["turnItems"] = said.clone().into();
        snapshot["projection"]["visibleTurnItems"] = visible.into();
        let news = News::Values(vec![snapshot]);
        runtime.update(move |app, tx| {
            let main = app.main_mut().expect("the main screen");
            main.heard(Event::Streamed { number, news });
            talia_native::app::poll(app, 0.0, tx);
        });
    };
    says(&mut runtime, "mark", MARK);
    watch(&mut runtime, 60);
    for (id, up) in [("one", false), ("two", true)] {
        let before = top_of(&runtime, MARK);
        says(&mut runtime, id, WORDS);
        if !up {
            glides(id, before, &watch(&mut runtime, 60), 0);
            continue;
        }
        watch(&mut runtime, 4);
        let (x, y) = runtime.find("linked-timeline").expect("the thread");
        runtime.wheel(x, y, 6.0);
        let all = watch(&mut runtime, 60);
        assert!(all.iter().all(|now| (now - all[0]).abs() < 0.6), "{all:?}");
    }
}
