//! Find, "Copy reference" and the keys to the last and next turn are for the conversation that the
//! keyboard is in: a side chat, or the thread beside it.

use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::pages::Page;
use talia_native::app::right::Surface;
use talia_native::app::workflows::Scope;
use talia_native::app::{App, Main};
use talia_native::scenes::NOW;
use talia_native::workflows_scenes;
use talia_native_client::commits::pulls::{Linked, PullRef};
use talia_native_client::navigate::FIND;
use talia_native_client::tabs::Where;
use talia_native_client::{Action, Call, Event, News};

use crate::forks::side_faults::{
    ASIDE, asked, hear_snapshot, item, open_aside, request, side_choice,
};
use crate::navigate::{command, follows, given_up, press};
use crate::palette_rest::{open_and_pick, rows};
use crate::send_flow::time_goes_on;
use crate::window::{actions, main_of};
use crate::{FRAME, SIZE, beside, goes_on, runs_under, scene, scene_in, settle};

const SIDE: Option<&str> = Some(ASIDE);
const FIELD: &str = "side-field-thread-aside";
/// What the keys of these two places start with.
const PANE: &str = "/side-pane-thread-aside/";

/// A side chat of this many turns, each a question and its answer, and with `more` at its end.
fn said(turns: usize, more: &[Value], requests: &Value) -> Value {
    let mut items = Vec::new();
    for turn in 0..turns {
        let (ask, reply) = (format!("side-ask-{turn}"), format!("side-answer-{turn}"));
        items.push(item(
            &ask,
            "user_message",
            json!({"messageId": ask, "text": format!("Aside {turn} on the lamp"),
                "attachments": [], "status": "completed"}),
        ));
        items.push(item(
            &reply,
            "assistant_message",
            json!({"messageId": reply, "text": "The lamp turns once a minute.\n\n".repeat(4),
                "streaming": false, "status": "completed"}),
        ));
    }
    items.extend_from_slice(more);
    for (at, item) in items.iter_mut().enumerate() {
        item["ordinal"] = json!(at + 1);
    }
    let rows: Vec<Value> = { items.iter().enumerate() }
        .map(|(at, item)| {
            json!({"position": at, "visibility": "local", "sourceThreadId": ASIDE,
                "sourceItemId": item["id"], "item": item})
        })
        .collect();
    json!({"kind": "snapshot", "snapshotSequence": 100, "projection": {
        "runs": [{"id": "run", "status": "running", "startedAt": "2026-12-21T10:00:00.000Z"}],
        "turnItems": items, "visibleTurnItems": rows, "runtimeRequests": requests,
    }})
}

fn turn_keys(main: &mut Main) {
    let key = |command: &str, key: &str| {
        json!({"command": command, "shortcut": {"key": key, "metaKey": false, "ctrlKey": false,
            "shiftKey": false, "altKey": true, "modKey": false}})
    };
    let mut config = main.server_config().value().clone();
    config["threadFind"] = json!(true);
    config["keybindings"] = json!([
        key("thread.previousTurn", "b"),
        key("thread.nextTurn", "n"),
        {"command": "chat.find", "shortcut": {"key": "f", "metaKey": false, "ctrlKey": false,
            "shiftKey": false, "altKey": false, "modKey": true}},
        {"command": "thread.copyReference", "shortcut": {"key": "c", "metaKey": false,
            "ctrlKey": false, "shiftKey": true, "altKey": false, "modKey": true}},
    ]);
    main.set_config(&config);
    main.origin = "https://box.example".to_owned();
}

/// A thread of forty turns, and beside it a side chat of twenty.
fn both() -> Runtime<App> {
    with(scene("turns"))
}

fn with(mut runtime: Runtime<App>) -> Runtime<App> {
    runtime.update(|app, _| turn_keys(app.main_mut().expect("the main screen")));
    open_aside(&mut runtime);
    hear_snapshot(&mut runtime, ASIDE, said(20, &[], &json!([])));
    runtime
}

/// The keyboard goes to the field of the side chat, or to the thread's.
fn focus(runtime: &mut Runtime<App>, side: Option<&str>) {
    runtime.frame(1.0);
    press(runtime, side.map_or("message", |_| FIELD));
    assert_eq!(main_of(runtime).side_has_keyboard(), side);
}

fn stroke(runtime: &mut Runtime<App>, event: KeyEvent) {
    runtime.frame(1.0);
    runtime.key(event);
    settle(runtime);
}

fn alt(letter: &str) -> KeyEvent {
    KeyEvent {
        key: Key::Text(letter.to_owned()),
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    }
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn words(runtime: &Runtime<App>) -> [Option<String>; 2] {
    let of = |main: &Main, side| main.find_of(side).map(|find| find.query.text.clone());
    [SIDE, None].map(|side| beside::talk(runtime, |main| of(main, side)))
}

fn some(words: &str) -> Option<String> {
    Some(words.to_owned())
}

/// What was asked of the server to find, by thread and words.
fn finds(runtime: &Runtime<App>) -> Vec<(u64, Call)> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == FIND => Some((*number, call.clone())),
        _ => None,
    });
    asked.collect()
}

/// The field rests, the server is asked, and it answers with these hits, at the first of them.
fn found(runtime: &mut Runtime<App>, side: Option<&str>, hits: &[&str]) {
    found_at(runtime, side, hits, 0);
}

/// The same, and the chosen hit is this one of the words in its row.
fn found_at(runtime: &mut Runtime<App>, side: Option<&str>, hits: &[&str], occurrence: u64) {
    let before = finds(runtime).len();
    // In the pane that shows it, as the clock does.
    let shown = Surface::Side(side.unwrap_or(ASIDE).to_owned());
    let panes = beside::of_panes(runtime, |main| {
        (main.surface() == Some(&shown)).then(|| main.pane())
    });
    let own = beside::talk(runtime, Main::pane);
    let pane = side.and_then(|_| panes.into_iter().flatten().next());
    let pane = pane.unwrap_or(own);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.in_pane(pane, |main| main.find_tick_of(side, NOW + 500));
    });
    settle(runtime);
    let asked = finds(runtime);
    assert_eq!(asked.len(), before + 1);
    let (number, call) = asked.last().expect("a request").clone();
    let own = main_of(runtime).thread_id().map(str::to_owned);
    let thread = side.map(str::to_owned).or(own);
    assert_eq!(call.payload["threadId"].as_str(), thread.as_deref());
    let each = occurrence + 1;
    let listed: Vec<Value> = { hits.iter().enumerate() }
        .map(|(at, hit)| {
            json!({"entryId": hit, "runId": null, "startIndex": at as u64 * each,
            "count": each})
        })
        .collect();
    let answer = json!({"snapshotSequence": 1, "totalMatches": hits.len() as u64 * each,
        "activeIndex": occurrence,
        "match": {"entryId": hits[0], "runId": null, "occurrence": occurrence}, "navigation": listed});
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
    });
    settle(runtime);
}

/// How many of `key` are drawn in the side chat and in the thread.
fn drawn(runtime: &Runtime<App>, key: &str) -> [usize; 2] {
    let all = runtime.elements().into_iter();
    let (side, own): (Vec<_>, Vec<_>) = all
        .filter(|one| !one.exiting && one.key.as_deref() == Some(key))
        .partition(|one| one.path.contains(PANE));
    [side.len(), own.len()]
}

fn label(runtime: &Runtime<App>, side: Option<&str>) -> String {
    beside::talk(runtime, |main| {
        main.find_of(side).expect("find is open").label()
    })
}

fn copied(runtime: &mut Runtime<App>) -> Option<String> {
    runtime.take_copy_request().map(|write| write.to_string())
}

fn current(runtime: &Runtime<App>) -> [Option<usize>; 2] {
    [SIDE, None].map(|side| beside::talk(runtime, |main| main.current_turn_of(side)))
}

#[test]
fn find_opens_where_the_keyboard_is() {
    for (side, bars) in [(SIDE, [1, 0]), (None, [0, 1])] {
        let mut runtime = both();
        focus(&mut runtime, side);
        stroke(&mut runtime, command('f'));
        assert_eq!(drawn(&runtime, "thread-find"), bars, "{side:?}");
        typed(&mut runtime, "lamp");
        let expected = match side {
            Some(_) => [some("lamp"), None],
            None => [None, some("lamp")],
        };
        assert_eq!(words(&runtime), expected);
    }
}

#[test]
fn find_in_a_side_chat_steps_through_its_hits_and_escape_gives_the_field_back() {
    let mut runtime = both();
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lamp");
    found(
        &mut runtime,
        SIDE,
        &["side-answer-1", "side-answer-9", "side-answer-19"],
    );
    assert_eq!(label(&runtime, SIDE), "1/3");
    assert!(runtime.find("side-answer-1").is_some(), "it is in sight");
    assert_eq!(drawn(&runtime, "thread-find-hit"), [1, 0]);
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert_eq!(label(&runtime, SIDE), "2/3");
    assert!(runtime.find("side-answer-9").is_some(), "it is in sight");
    let back = KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    };
    stroke(&mut runtime, back);
    assert_eq!(label(&runtime, SIDE), "1/3");

    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    assert_eq!(words(&runtime), [None, None]);
    assert_eq!(drawn(&runtime, "thread-find-hit"), [0, 0]);
    // The keyboard is in the side chat's field again, and its turn goes on.
    typed(&mut runtime, "ab");
    let chat = main_of(&runtime).side_chat(ASIDE).expect("the side chat");
    assert_eq!(chat.field.text, "ab");
    assert_eq!(crate::window::stops_of(&runtime, ASIDE).len(), 0);
}

/// The answer of the find is heard together with more of what the chat's agent writes: it goes to the
/// hit, and not along to the end.
#[test]
fn a_hit_in_a_side_chat_wins_over_what_its_agent_writes() {
    let mut runtime = with(scene_in("turns", SIZE, goes_on));
    let goes = |runtime: &mut Runtime<App>| {
        for _ in 0..60 {
            time_goes_on(runtime);
            runtime.frame(FRAME);
        }
    };
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lamp");
    goes(&mut runtime);
    let (number, call) = finds(&runtime).pop().expect("the server is asked");
    assert_eq!(call.payload["threadId"], ASIDE);
    assert!(
        runtime.find("side-answer-1").is_none(),
        "it reads at the end"
    );
    let answer = json!({"snapshotSequence": 1, "totalMatches": 1, "activeIndex": 0,
        "match": {"entryId": "side-answer-1", "runId": null, "occurrence": 0},
        "navigation": [{"entryId": "side-answer-1", "runId": null, "startIndex": 0, "count": 1}]});
    let text = "It is lit at dusk.\n\n".repeat(4);
    let more = json!({"text": text, "streaming": true});
    let mut snapshot = said(20, &[item("more", "assistant_message", more)], &json!([]));
    snapshot["snapshotSequence"] = json!(101);
    let follow = { actions(&runtime).iter().rev() }.find_map(|action| match action {
        Action::Follow { number, follow } if follow.payload["threadId"] == ASIDE => Some(*number),
        _ => None,
    });
    let follow = follow.expect("the side chat is followed");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
        main.heard(Event::Streamed {
            number: follow,
            news: News::Values(vec![snapshot]),
        });
        tx.request_poll();
    });
    goes(&mut runtime);
    assert!(runtime.find("side-answer-1").is_some(), "it is in sight");
    assert_eq!(drawn(&runtime, "thread-find-hit"), [1, 0]);
    assert!(main_of(&runtime).side_away(ASIDE));
}

#[test]
fn two_finds_keep_their_own_words_place_and_marks() {
    let mut runtime = both();
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "minute");
    found(&mut runtime, SIDE, &["side-answer-2", "side-answer-3"]);
    focus(&mut runtime, None);
    // The marks of the one are not in the other, though both conversations have such words.
    assert_eq!(drawn(&runtime, "thread-find-hit"), [1, 0]);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lamp");
    assert_eq!(words(&runtime), [some("minute"), some("lamp")]);
    found(&mut runtime, None, &["answer-0", "answer-1", "answer-39"]);
    let labels = |runtime: &Runtime<App>| [SIDE, None].map(|side| label(runtime, side));
    assert_eq!(labels(&runtime), ["1/2", "1/3"]);
    assert_eq!(drawn(&runtime, "thread-find-hit"), [1, 1]);
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert_eq!(labels(&runtime), ["1/2", "2/3"]);
    // Escape closes the one that the keyboard is in.
    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    assert_eq!(words(&runtime), [some("minute"), None]);
    assert_eq!(drawn(&runtime, "thread-find-hit"), [1, 0]);
}

/// The buttons of a bar are for its own find, also while the keyboard is in the other conversation.
#[test]
fn a_bar_is_pressed_while_the_keyboard_is_in_the_other_conversation() {
    let mut runtime = both();
    focus(&mut runtime, None);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lamp");
    found(&mut runtime, None, &["answer-0", "answer-1", "answer-39"]);
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "minute");
    found(&mut runtime, SIDE, &["side-answer-2", "side-answer-3"]);
    let button = |runtime: &mut Runtime<App>, side: Option<&str>, key: &str| {
        let all = runtime.elements().into_iter();
        let mut all = all.filter(|one| one.key.as_deref() == Some(key));
        let found = all.find(|one| one.path.contains(PANE) == side.is_some());
        let [x, y, wide, high] = found.unwrap_or_else(|| panic!("no {key}")).rect;
        let (x, y) = (x + wide / 2.0, y + high / 2.0);
        runtime.pointer_move(x, y);
        settle(runtime);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        settle(runtime);
    };
    let labels = |runtime: &Runtime<App>| [SIDE, None].map(|side| label(runtime, side));
    button(&mut runtime, None, "thread-find-next");
    assert_eq!(labels(&runtime), ["1/2", "2/3"]);
    button(&mut runtime, SIDE, "thread-find-next");
    assert_eq!(labels(&runtime), ["2/2", "2/3"]);
    button(&mut runtime, None, "thread-find-close");
    assert_eq!(words(&runtime), [some("minute"), None]);
    button(&mut runtime, SIDE, "thread-find-close");
    assert_eq!(words(&runtime), [None, None]);
}

#[test]
fn closing_the_side_chat_or_showing_another_tab_ends_its_find() {
    let away: [fn(&mut Main); 2] = [
        |main| main.close_surface(&format!("side:{ASIDE}")),
        |main| main.open_files(),
    ];
    for leave in away {
        let mut runtime = both();
        focus(&mut runtime, None);
        stroke(&mut runtime, command('f'));
        typed(&mut runtime, "horn");
        focus(&mut runtime, SIDE);
        stroke(&mut runtime, command('f'));
        typed(&mut runtime, "lamp");
        runtime.update(|app, _| leave(app.main_mut().expect("the main screen")));
        settle(&mut runtime);
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.open_side_chat(ASIDE);
        });
        settle(&mut runtime);
        assert_eq!(words(&runtime), [None, some("horn")]);
        assert_eq!(drawn(&runtime, "thread-find"), [0, 1]);
    }
}

#[test]
fn the_link_of_the_conversation_with_the_keyboard_is_copied() {
    let key = || {
        let mut event = command('c');
        event.mods.shift = true;
        event
    };
    let mut runtime = both();
    let own = main_of(&runtime).thread_id().expect("a thread").to_owned();
    for (side, thread) in [(SIDE, ASIDE), (None, own.as_str())] {
        focus(&mut runtime, side);
        stroke(&mut runtime, key());
        let link = copied(&mut runtime).expect("something copied");
        assert!(link.starts_with("https://box.example/threads/"), "{link}");
        assert!(link.ends_with(&format!("/{thread}")), "{link}");
        // And from the palette, which is open over it.
        open_and_pick(&mut runtime, "Copy thread");
        assert_eq!(copied(&mut runtime), Some(link));
    }
}

/// What the palette's rows for copying a link copy, by their names.
fn copies(runtime: &mut Runtime<App>, side: &str) -> Vec<(String, String)> {
    stroke(runtime, command('k'));
    let names = rows(runtime).into_iter().map(|row| row.0);
    let names: Vec<String> = names
        .filter(|name| ["Copy PR link", "Copy thread"].contains(&&**name))
        .collect();
    stroke(runtime, KeyEvent::from(Key::Escape));
    let field = format!("side-field-{side}");
    let copy = |name: String| {
        press(runtime, &field);
        open_and_pick(runtime, &name);
        let value = copied(runtime).expect("something copied");
        (name, value)
    };
    names.into_iter().map(copy).collect()
}

/// The side chat works in the folder of its thread: the pull request of that branch is not its own.
#[test]
fn a_side_chat_copies_a_pull_request_only_when_it_is_linked_to_it() {
    for linked in [false, true] {
        let mut runtime = both();
        let url = "https://git.example/harbour/lamp/pull/7";
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            let mut view = main.view.clone();
            let shell = Arc::make_mut(&mut view.shell);
            let at = { shell.threads.iter() }.position(|row| row.id == ASIDE);
            let row = Arc::make_mut(&mut shell.threads[at.expect("its row")]);
            row.pull = Some(PullRef {
                number: 7,
                url: url.to_owned(),
                ..PullRef::default()
            });
            row.linked_pull = linked.then(|| Linked {
                number: 7,
                url: url.to_owned(),
                ..Linked::default()
            });
            main.show_at_once(view);
        });
        settle(&mut runtime);
        focus(&mut runtime, SIDE);
        let mut event = command('c');
        event.mods.shift = true;
        stroke(&mut runtime, event);
        let value = copied(&mut runtime).expect("something copied");
        assert_eq!(value == url, linked, "{value}");
        // The palette has both, each once, and nothing of the thread behind.
        let mut copies = copies(&mut runtime, ASIDE);
        let (title, link) = copies.pop().expect("a row");
        assert_eq!(title, "Copy thread");
        assert!(link.ends_with(&format!("/{ASIDE}")), "{link}");
        let request = ("Copy PR link".to_owned(), url.to_owned());
        assert_eq!(copies, Vec::from_iter(linked.then_some(request)));
    }
}

#[test]
fn the_turn_keys_step_through_the_conversation_with_the_keyboard() {
    for (side, at) in [(SIDE, 0), (None, 1)] {
        let mut runtime = both();
        focus(&mut runtime, side);
        let before = current(&runtime);
        let first = before[at].expect("a turn is read");
        for (key, turn) in [("b", first - 1), ("b", first - 2), ("n", first - 1)] {
            stroke(&mut runtime, alt(key));
            let now = current(&runtime);
            assert_eq!(now[at], Some(turn), "{side:?} {key}");
            assert!(now[1 - at].is_some());
            assert_eq!(now[1 - at], before[1 - at], "the other one stays");
        }
        assert_eq!(main_of(&runtime).side_has_keyboard(), side);
    }
}

/// With a question over its field the digits answer it, and the three go on working.
#[test]
fn a_question_over_the_field_keeps_its_keys() {
    let mut runtime = both();
    let question = asked(&[("station", ["Fog", "Tides"])]);
    let waits = json!([request("ask", "user_input", "pending")]);
    hear_snapshot(&mut runtime, ASIDE, said(20, &[question], &waits));
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    assert_eq!(words(&runtime), [some(""), None]);
    typed(&mut runtime, "2");
    assert_eq!(words(&runtime), [some("2"), None], "a digit is a word here");
    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    assert_eq!(words(&runtime), [None, None]);
    stroke(&mut runtime, alt("2"));
    assert_eq!(side_choice(&runtime), ["Tides"]);
}

/// A subagent is read beside the thread and takes no messages.
#[test]
fn the_keys_work_in_a_subagent_that_has_no_field() {
    let mut runtime = both();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let row = { shell.threads.iter_mut() }.find(|row| row.id == ASIDE);
        let row = Arc::make_mut(row.expect("its row"));
        row.kin.side_chat = false;
        row.kin.agent = true;
        main.show_at_once(view);
    });
    runs_under(&mut runtime, ASIDE, "t1");
    assert!(runtime.find(FIELD).is_none());
    // A press on its words gives it the keyboard.
    runtime.click("side-answer-19");
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).side_has_keyboard(), SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lamp");
    assert_eq!(words(&runtime), [some("lamp"), None]);
    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    assert_eq!(words(&runtime), [None, None]);
}

#[test]
fn the_palette_finds_where_the_keyboard_was() {
    for side in [SIDE, None] {
        let mut runtime = both();
        focus(&mut runtime, side);
        open_and_pick(&mut runtime, "Find in current thread");
        let open = words(&runtime).map(|words| words.is_some());
        assert_eq!(open, [side.is_some(), side.is_none()]);
        // The keyboard is in that bar, and not in the message field the palette gives it back to.
        typed(&mut runtime, "lamp");
        let expected = match side {
            Some(_) => [some("lamp"), None],
            None => [None, some("lamp")],
        };
        assert_eq!(words(&runtime), expected);
    }
}

/// A server without find has none in either place, and the palette does not list it.
#[test]
fn nothing_opens_where_the_server_cannot_find() {
    let mut runtime = both();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["threadFind"] = json!(false);
        main.set_config(&config);
    });
    settle(&mut runtime);
    for side in [SIDE, None] {
        focus(&mut runtime, side);
        assert!(!main_of(&runtime).finds(side));
        stroke(&mut runtime, command('f'));
        assert_eq!(words(&runtime), [None, None]);
    }
}

/// Beside a workflow's run, where the page is not the thread's.
/// A thread of a run, by its id.
const NOTES: &str = "thread-notes";

/// The page of the workflows, with a thread of twenty turns beside a run. `twice`: the side panel
/// has shown it before, and goes on.
fn beside_a_run(twice: bool) -> Runtime<App> {
    let mut runtime = scene_in("queue", (1_900.0, 900.0), || NOW);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&workflows_scenes::config());
        turn_keys(main);
        let mut view = main.view.clone();
        let shell = Arc::make_mut(&mut view.shell);
        let mut row = (**shell.threads.first().expect("a row")).clone();
        row.id = NOTES.to_owned();
        shell.threads.push(Arc::new(row));
        main.show_at_once(view);
        if twice {
            main.open_side_chat(NOTES);
        }
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_page(Page::Workflows);
        main.set_workflows(&[workflows_scenes::list()]);
        main.set_workflows_scope(Scope::NeedsYou);
        main.set_workflow_detail(&workflows_scenes::release_with_links());
        main.show_workflows_detail(true);
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let links = main.workflow_links(None).in_app;
        let thread = links.into_iter().find(|one| one.thread() == Some(NOTES));
        main.toggle_workflow_beside(thread.cloned().expect("a thread of the run"));
    });
    settle(&mut runtime);
    hear_snapshot(&mut runtime, NOTES, said(20, &[], &json!([])));
    runtime
}

#[test]
fn the_keys_work_in_a_thread_beside_a_run() {
    let mut runtime = beside_a_run(false);
    runtime.click("side-field-thread-notes");
    settle(&mut runtime);
    let side = Some(NOTES);
    let last = main_of(&runtime).current_turn_of(side).expect("a turn");
    stroke(&mut runtime, alt("b"));
    assert_eq!(main_of(&runtime).current_turn_of(side), Some(last - 1));
    let mut event = command('c');
    event.mods.shift = true;
    stroke(&mut runtime, event);
    let link = copied(&mut runtime).expect("something copied");
    assert!(link.ends_with("/thread-notes"), "{link}");
    // The palette lists the same two.
    let copies = copies(&mut runtime, NOTES);
    assert_eq!(copies, [("Copy thread".to_owned(), link)]);
    press(&mut runtime, "side-field-thread-notes");
    open_and_pick(&mut runtime, "Find in current thread");
    typed(&mut runtime, "lamp");
    let find = main_of(&runtime).find_of(side).expect("find is open");
    assert_eq!(find.query.text, "lamp");
    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    assert!(main_of(&runtime).find_of(side).is_none());
    stroke(&mut runtime, command('f'));
    assert!(main_of(&runtime).find_of(side).is_some());
    assert!(runtime.find("thread-find").is_some());
}

/// The same side chat beside a run and in another pane: find is open in both, and goes on in the
/// one with the keyboard.
#[test]
fn find_goes_on_in_the_pane_with_the_keyboard() {
    let fields = |runtime: &Runtime<App>, key: &str| {
        let all = runtime.elements().into_iter();
        let all = all.filter(|one| !one.exiting && one.key.as_deref() == Some(key));
        let mut all: Vec<_> = all.map(|one| (one.rect[0], one.path.to_string())).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.into_iter().map(|one| one.1).collect::<Vec<_>>()
    };
    let has_keyboard = |runtime: &Runtime<App>, field: &str| {
        let held = runtime.elements().into_iter().find(|one| one.focused);
        let held = held.map(|one| one.path.to_string()).unwrap_or_default();
        assert!(held.starts_with(field), "{held:?} is not in {field:?}");
    };
    for (at, other) in [(0, 1), (1, 0)] {
        let mut runtime = beside_a_run(true);
        let shown = fields(&runtime, "side-field-thread-notes");
        assert_eq!(shown.len(), 2, "{shown:?}");
        // From one to the other and back: what is typed goes to the one that was pressed.
        for to in [at, other, at] {
            runtime.click(&shown[to]);
            settle(&mut runtime);
            has_keyboard(&runtime, &shown[to]);
        }
        stroke(&mut runtime, command('f'));
        let bars = fields(&runtime, "thread-find-field");
        assert_eq!(bars.len(), 2);
        has_keyboard(&runtime, &bars[at]);
        typed(&mut runtime, "lamp");
        let find = main_of(&runtime).find_of(Some(NOTES));
        assert_eq!(find.expect("find is open").query.text, "lamp");
        // Both lists are at their end, and only this one goes to the hit.
        assert!(fields(&runtime, "side-ask-2").is_empty());
        found(&mut runtime, Some(NOTES), &["side-ask-2"]);
        let gone = fields(&runtime, "side-ask-2");
        let pane = |path: &str| path.split("/side-pane-").next().map(str::to_owned);
        assert_eq!(gone.len(), 1, "{gone:?}");
        assert_eq!(pane(&gone[0]), pane(&shown[at]));
        // Closed, the message field of the same pane has the keyboard.
        stroke(&mut runtime, KeyEvent::from(Key::Escape));
        has_keyboard(&runtime, &shown[at]);
    }
}

/// The elements of this key, from the left: in the two panes with the same side chat.
fn both_panes(runtime: &Runtime<App>, key: &str) -> Vec<String> {
    let all = runtime.elements().into_iter();
    let all = all.filter(|one| !one.exiting && one.key.as_deref() == Some(key));
    let mut all: Vec<_> = all.map(|one| (one.rect[0], one.path.to_string())).collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.into_iter().map(|one| one.1).collect()
}

/// A press of the pointer on this, by its key or its path. What follows it is for the caller to
/// draw: `Runtime::click` lands every motion first.
pub(crate) fn push(runtime: &mut Runtime<App>, what: &str) {
    settle(runtime);
    let found = runtime
        .elements()
        .into_iter()
        .find(|one| !one.exiting && (one.key.as_deref() == Some(what) || *one.path == *what));
    let Some(found) = found else {
        panic!("no {what}");
    };
    let [x, y, wide, high] = found.rect;
    let (x, y) = (x + wide / 2.0, y + high / 2.0);
    runtime.pointer_move(x, y);
    settle(runtime);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
}

/// The one thing with the keyboard, by its path.
fn held(runtime: &Runtime<App>) -> String {
    let held = runtime.elements().into_iter().filter(|one| one.focused);
    let held: Vec<String> = held.map(|one| one.path.to_string()).collect();
    assert_eq!(held.len(), 1, "{held:?}");
    held.into_iter().next().unwrap_or_default()
}

fn tab_key(back: bool) -> KeyEvent {
    KeyEvent {
        key: Key::Tab,
        mods: Mods {
            shift: back,
            ..Mods::default()
        },
    }
}

/// Tab and Shift+Tab until the keyboard is in `field`, as far as from one pane to the other. What is
/// typed then is in it.
fn walk_to(runtime: &mut Runtime<App>, field: &str, back: bool) {
    for _ in 0..200 {
        stroke(runtime, tab_key(back));
        if held(runtime).starts_with(field) {
            return;
        }
    }
    panic!("{field} is not reached, back: {back}");
}

/// The same side chat in two panes, and the keyboard goes between them by Tab: every key is for the
/// pane that it is in, also where Tab stops at fields only, as on a Mac.
#[test]
fn tab_goes_from_one_pane_to_the_other_and_the_keys_follow() {
    for (controls, back) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut runtime = beside_a_run(true);
        runtime.set_full_keyboard_access(controls);
        let fields = both_panes(&runtime, "side-field-thread-notes");
        assert_eq!(fields.len(), 2);
        push(&mut runtime, &fields[0]);
        settle(&mut runtime);
        let mut said = String::new();
        for to in [1, 0, 1] {
            let way = format!("controls: {controls}, back: {back}, to {to}");
            walk_to(&mut runtime, &fields[to], back);
            typed(&mut runtime, "a");
            said.push('a');
            assert!(held(&runtime).starts_with(&fields[to]), "{way}");
            let chat = main_of(&runtime).side_chat(NOTES).expect("the chat");
            assert_eq!(chat.field.text, said, "{way}");
            assert_eq!(main_of(&runtime).side_has_keyboard(), Some(NOTES));

            stroke(&mut runtime, command('f'));
            let bars = both_panes(&runtime, "thread-find-field");
            assert!(held(&runtime).starts_with(&bars[to]), "{way}");
            stroke(&mut runtime, KeyEvent::from(Key::Escape));
            assert!(both_panes(&runtime, "thread-find").is_empty());
            assert!(held(&runtime).starts_with(&fields[to]), "{way}");
        }
    }
}

/// From the find bar of the one to that of the other, where Tab stops at fields only.
#[test]
fn tab_goes_from_bar_to_bar() {
    let mut runtime = beside_a_run(true);
    runtime.set_full_keyboard_access(false);
    let fields = both_panes(&runtime, "side-field-thread-notes");
    push(&mut runtime, &fields[0]);
    settle(&mut runtime);
    stroke(&mut runtime, command('f'));
    let bars = both_panes(&runtime, "thread-find-field");
    for (to, back) in [(1, false), (0, true)] {
        walk_to(&mut runtime, &bars[to], back);
        typed(&mut runtime, "a");
        assert!(held(&runtime).starts_with(&bars[to]));
    }
    let find = main_of(&runtime).find_of(Some(NOTES));
    assert!(find.expect("find is open").query.text.contains('a'));
}

/// The turn keys go on from what their own pane shows, whichever of the two moved last.
#[test]
fn the_turn_keys_go_by_the_pane_with_the_keyboard() {
    let mut runtime = beside_a_run(true);
    let fields = both_panes(&runtime, "side-field-thread-notes");
    let turn = |runtime: &Runtime<App>| main_of(runtime).current_turn_of(Some(NOTES));
    // At its end the higher pane shows more, and so begins at an earlier turn.
    push(&mut runtime, &fields[1]);
    settle(&mut runtime);
    let other = turn(&runtime).expect("a turn is read");
    push(&mut runtime, &fields[0]);
    settle(&mut runtime);
    let last = turn(&runtime).expect("a turn is read");
    assert!(last - 5 < other - 1, "{last} and {other} tell them apart");
    for step in 1..=5 {
        stroke(&mut runtime, alt("b"));
        assert_eq!(turn(&runtime), Some(last - step));
    }
    // The other one still is at its end, and goes back from there.
    push(&mut runtime, &fields[1]);
    settle(&mut runtime);
    assert_eq!(turn(&runtime), Some(other));
    stroke(&mut runtime, alt("b"));
    assert_eq!(turn(&runtime), Some(other - 1));
    push(&mut runtime, &fields[0]);
    settle(&mut runtime);
    assert_eq!(turn(&runtime), Some(last - 5));
    stroke(&mut runtime, alt("n"));
    assert_eq!(turn(&runtime), Some(last - 4));
}

/// Where the middle of this is, from the top of the window.
fn stands(runtime: &Runtime<App>, key: &str) -> Option<f32> {
    let all = runtime.elements().into_iter();
    let one = all
        .filter(|one| !one.exiting && one.path.contains(PANE))
        .find(|one| one.key.as_deref() == Some(key))?;
    Some(one.rect[1] + one.rect[3] / 2.0)
}

/// The side chat goes to a tab and back. The bar, its words, the hit and the keyboard come along, and
/// no picture shows its end meanwhile.
#[test]
fn a_find_goes_along_to_a_tab_and_back() {
    for size in [(1_360.0, 800.0), (400.0, 800.0)] {
        let mut runtime = with(scene_in("turns", size, || NOW));
        focus(&mut runtime, SIDE);
        stroke(&mut runtime, command('f'));
        typed(&mut runtime, "lamp");
        let hits = ["side-answer-1", "side-answer-9", "side-answer-19"];
        found(&mut runtime, SIDE, &hits);
        stroke(&mut runtime, KeyEvent::from(Key::Enter));
        assert_eq!(label(&runtime, SIDE), "2/3");
        for way in ["to-tab", "to-panel", "to-tab"] {
            push(&mut runtime, way);
            for frame in 0..4 {
                runtime.frame(1.0 / 60.0);
                let at = stands(&runtime, "side-answer-9");
                assert!(at.is_some(), "{size:?} {way}, frame {frame}");
                assert_eq!(stands(&runtime, "side-ask-19"), None, "{way}: the end");
            }
            settle(&mut runtime);
            let hit = stands(&runtime, "thread-find-hit").expect("the hit is marked");
            assert!(hit > 0.0 && hit < size.1, "{size:?} {way}: {hit}");
            assert_eq!(label(&runtime, SIDE), "2/3");
            let held = held(&runtime);
            assert!(held.contains("/thread-find-field"), "{way}: {held}");
        }
        typed(&mut runtime, "s");
        assert_eq!(words(&runtime)[0], some("lamps"));
        stroke(&mut runtime, KeyEvent::from(Key::Escape));
        assert!(held(&runtime).contains(&format!("/{FIELD}")));
    }
}

/// A hit that the reader has scrolled away from the middle stays at its height, and so does one that
/// was in sight when it was chosen.
#[test]
fn a_hit_that_is_not_in_the_middle_stays_where_it_is() {
    // The last one of an answer is far below the top edge of its row.
    for (size, chosen, occurrence) in [
        ((400.0, 800.0), false, 0),
        ((400.0, 800.0), true, 0),
        ((400.0, 800.0), false, 3),
        ((1_360.0, 800.0), false, 0),
        ((1_360.0, 800.0), false, 3),
    ] {
        let mut runtime = with(scene_in("turns", size, || NOW));
        focus(&mut runtime, SIDE);
        stroke(&mut runtime, command('f'));
        typed(&mut runtime, "lamp");
        let hits = ["side-answer-8", "side-answer-9"];
        found_at(&mut runtime, SIDE, &hits, occurrence);
        let height = |runtime: &Runtime<App>| stands(runtime, "thread-find-hit");
        let middle = height(&runtime).expect("the hit is marked");
        if chosen {
            stroke(&mut runtime, KeyEvent::from(Key::Enter));
            assert_eq!(label(&runtime, SIDE), "2/2");
        } else {
            let (x, y) = runtime.find(FIELD).expect("the field");
            runtime.wheel(x, y - 200.0, -120.0);
            settle(&mut runtime);
        }
        let before = height(&runtime).expect("the hit is in sight");
        assert!((before - middle).abs() > 50.0, "{before} is the middle");
        // Often enough to see a small difference grow.
        for way in ["to-tab", "to-panel", "to-tab", "to-panel", "to-tab"] {
            push(&mut runtime, way);
            for frame in 0..4 {
                runtime.frame(1.0 / 60.0);
                let at = height(&runtime).expect("the hit is there");
                let what = format!("{size:?} {chosen} {occurrence} {way}, frame {frame}");
                assert!((at - before).abs() < 1.5, "{what}: {before} became {at}");
            }
            settle(&mut runtime);
            let at = height(&runtime).expect("the hit is there");
            assert!((at - before).abs() < 1.5, "{way}: {before} became {at}");
        }
    }
}

/// Below the chat there is less room than the hit has above it: it is in sight all the same.
#[test]
fn a_hit_is_in_sight_below_the_chat_too() {
    let mut runtime = both();
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lamp");
    found(&mut runtime, SIDE, &["side-answer-9"]);
    let panel = main_of(&runtime).layout().and_then(|layout| layout.panel());
    let tab = panel
        .and_then(|panel| panel.active.clone())
        .expect("its tab");
    for to in [Where::Below, Where::Panel, Where::Below] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.move_windows(std::slice::from_ref(&tab), to);
        });
        for frame in 0..4 {
            runtime.frame(1.0 / 60.0);
            let list = { runtime.elements().into_iter() }
                .find(|one| {
                    !one.exiting && { one.key.as_deref() }
                        .is_some_and(|key| key.starts_with("side-timeline"))
                })
                .expect("the side chat");
            let [_, top, _, high] = list.rect;
            let hit = stands(&runtime, "thread-find-hit").expect("the hit is there");
            let inside = (top..top + high).contains(&hit);
            assert!(inside, "{to:?}, frame {frame}: {hit} in {top} and {high}");
        }
        settle(&mut runtime);
    }
}

/// Written in, while the find stays open, the field has the keyboard after the move.
#[test]
fn the_message_field_keeps_the_keyboard_beside_an_open_find() {
    let mut runtime = both();
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lamp");
    focus(&mut runtime, SIDE);
    typed(&mut runtime, "ab");
    push(&mut runtime, "to-tab");
    settle(&mut runtime);
    assert!(held(&runtime).contains(&format!("/{FIELD}")));
    typed(&mut runtime, "c");
    let chat = main_of(&runtime).side_chat(ASIDE).expect("the side chat");
    assert_eq!(chat.field.text, "abc");
    assert_eq!(words(&runtime)[0], some("lamp"));
}

/// Without a find the same words stay at the top, and one who was at the end stays there.
#[test]
fn the_place_in_a_side_chat_goes_along_to_a_tab_and_back() {
    let mut runtime = both();
    focus(&mut runtime, SIDE);
    push(&mut runtime, "to-tab");
    settle(&mut runtime);
    assert!(stands(&runtime, "side-answer-19").is_some(), "at its end");
    push(&mut runtime, "to-panel");
    settle(&mut runtime);
    assert!(stands(&runtime, "side-answer-19").is_some(), "at its end");
    for _ in 0..8 {
        stroke(&mut runtime, alt("b"));
    }
    let turn = |runtime: &Runtime<App>| main_of(runtime).current_turn_of(SIDE);
    let read = turn(&runtime).expect("a turn is read");
    assert!(read < 15, "{read}");
    for way in ["to-tab", "to-panel", "to-tab"] {
        push(&mut runtime, way);
        runtime.frame(1.0 / 60.0);
        assert!(stands(&runtime, "side-ask-19").is_none(), "{way}: the end");
        settle(&mut runtime);
        assert_eq!(turn(&runtime), Some(read), "{way}");
    }
    // Closed and opened again it is at its end, as ever.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.close_surface(&format!("side:{ASIDE}"));
    });
    settle(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_side_chat(ASIDE);
    });
    settle(&mut runtime);
    assert!(stands(&runtime, "side-answer-19").is_some());
}

#[test]
fn the_bar_is_whole_in_a_narrow_window() {
    let mut runtime = with(scene_in("turns", (400.0, 800.0), || NOW));
    assert_eq!(
        main_of(&runtime).surface(),
        Some(&Surface::Side(ASIDE.to_owned()))
    );
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    for key in ["thread-find", "thread-find-next", "thread-find-close"] {
        let found = { runtime.elements().into_iter() }
            .find(|one| one.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no {key}"));
        let [x, y, wide, high] = found.rect;
        assert!(x >= 0.0 && x + wide <= 400.0, "{key}: {x} {wide}");
        assert!(y >= 0.0 && y + high <= 800.0, "{key}: {y} {high}");
    }
}

/// A side chat whose one turn is over: a long message, then work with a word of the agent in it,
/// and the answer.
fn folded() -> Value {
    let done = |mut item: Value| {
        item["status"] = json!("completed");
        item
    };
    let long = format!("{}The lantern is last.", "Look at the stairs.\n".repeat(40));
    let agent = |id: &str, text: &str| {
        let more = json!({"messageId": id, "text": text, "streaming": false});
        done(item(id, "assistant_message", more))
    };
    let command = |id: &str| {
        let more = json!({"input": "ls", "output": "", "exitCode": 0});
        done(item(id, "command_execution", more))
    };
    let items = [
        done(item(
            "long",
            "user_message",
            json!({"messageId": "long", "text": long, "attachments": []}),
        )),
        command("step-1"),
        agent("between", "The lantern is in the shed."),
        command("step-2"),
        agent("last", "It is found."),
    ];
    let mut said = said(0, &items, &json!([]));
    said["projection"]["runs"][0]["status"] = json!("completed");
    said["projection"]["runs"][0]["completedAt"] = json!("2026-12-21T10:01:00.000Z");
    said
}

/// What a hit is folded in opens for it, in the side chat as in the thread, and closes again by
/// its own button.
#[test]
fn a_hit_in_what_is_folded_is_opened_and_can_be_folded_again() {
    let mut runtime = both();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference("oneFoldPerTurn", json!(true));
    });
    hear_snapshot(&mut runtime, ASIDE, folded());
    let labelled = |runtime: &Runtime<App>, label: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.path.contains(PANE) && one.label.as_deref() == Some(label))
    };
    assert!(labelled(&runtime, "Show full message"));
    assert_eq!(drawn(&runtime, "between"), [0, 0]);
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lantern");
    found(&mut runtime, SIDE, &["long", "between"]);
    assert!(labelled(&runtime, "Show less"), "the message is whole");
    assert_eq!(drawn(&runtime, "thread-find-hit"), [1, 0]);
    stroke(&mut runtime, KeyEvent::from(Key::Enter));
    assert_eq!(drawn(&runtime, "between"), [1, 0]);
    assert_eq!(drawn(&runtime, "thread-find-hit"), [1, 0]);
    // It stays open without the find, as in the thread, until it is folded.
    stroke(&mut runtime, KeyEvent::from(Key::Escape));
    assert_eq!(drawn(&runtime, "between"), [1, 0]);
    assert_eq!(drawn(&runtime, "fold"), [1, 0]);
    press(&mut runtime, "fold");
    assert_eq!(drawn(&runtime, "between"), [0, 0]);
}

/// The server stops counting for a side chat that is deleted.
#[test]
fn deleting_a_side_chat_gives_up_what_its_find_asked_for() {
    let mut runtime = both();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut config = main.server_config().value().clone();
        config["threadFindProgressive"] = json!(true);
        main.set_config(&config);
    });
    focus(&mut runtime, SIDE);
    stroke(&mut runtime, command('f'));
    typed(&mut runtime, "lamp");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.find_tick_of(SIDE, NOW + 500);
    });
    settle(&mut runtime);
    let number = follows(&runtime).last().expect("a stream").0;
    assert!(!given_up(&runtime, number));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.ask_delete_side(ASIDE);
        main.delete_side();
    });
    let call = { actions(&runtime).iter() }
        .find_map(|action| match action {
            Action::Call { number, call } if call.payload["type"] == "thread.delete" => {
                Some(*number)
            }
            _ => None,
        })
        .expect("the delete");
    crate::many::answer(&mut runtime, call, Ok(json!({"sequence": 101})));
    assert!(main_of(&runtime).side_chat(ASIDE).is_none());
    assert!(given_up(&runtime, number));
}
