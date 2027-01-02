//! A press on an action of the list shows what it does before the server has answered
//! (`app/outbox.rs`), and what the server says counts in the end.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::short_drag::Verb;
use talia_native_client::shell::{Section, ThreadRow, ThreadState};
use talia_native_client::usage::iso;
use talia_native_client::{Action, Event, NOT_CONNECTED, NOT_REACHED, Refusal, Store, View};
use talia_native_testing::{Home, Server};

use crate::drag::hold;
use crate::one_list::{pair_both, serve, started};
use crate::server::until;
use crate::threads::{choose, on_a_real_server, right_click, row_of};
use crate::tidy::pick;
use crate::window::{actions, main_of, toast, toasted};
use crate::{enter, scene, settle};

const SETTLE: &str = "t3/card/row-buttons/row-settle";

/// The commands that change a thread, each with the number its answer goes by.
fn told(runtime: &Runtime<App>) -> Vec<(u64, String)> {
    let mut all = Vec::new();
    for action in actions(runtime) {
        if let Action::Call { number, call } = action
            && let Some(kind) = call.payload["type"].as_str()
            && kind.starts_with("thread.")
            && kind != "thread.visit"
        {
            all.push((*number, kind.to_owned()));
        }
    }
    all
}

fn kinds(runtime: &Runtime<App>) -> Vec<String> {
    told(runtime).into_iter().map(|(_, kind)| kind).collect()
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("a screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

/// The server took the newest command, which stands at `sequence` in its log.
fn taken(runtime: &mut Runtime<App>, sequence: i64) {
    let number = told(runtime).last().expect("a command").0;
    answer(runtime, number, Ok(json!({ "sequence": sequence })));
}

fn refused(tag: &str, text: &str) -> Result<Value, Refusal> {
    Err(Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    })
}

/// The server's list arrives, as far as `sequence`, with `t3` changed.
fn news(
    runtime: &mut Runtime<App>,
    list: &View,
    sequence: i64,
    change: impl FnOnce(&mut ThreadRow),
) {
    let mut view = list.clone();
    view.connection = Connection::Connected { failures: 0 };
    let shell = Arc::make_mut(&mut view.shell);
    shell.sequence = Some(sequence);
    let row = shell.threads.iter_mut().find(|row| row.id == "t3");
    change(Arc::make_mut(row.expect("the thread")));
    runtime.update(|app, _| app.main_mut().expect("a screen").show_at_once(view));
    settle(runtime);
}

fn as_it_was(_: &mut ThreadRow) {}

/// A list of the server at 10, where `t3` is an active thread.
fn listed() -> (Runtime<App>, View) {
    let mut runtime = scene("several");
    let list = main_of(&runtime).view.clone();
    news(&mut runtime, &list, 10, as_it_was);
    assert_eq!(t3(&runtime).section, Section::Active);
    (runtime, list)
}

fn t3(runtime: &Runtime<App>) -> &ThreadRow {
    main_of(runtime)
        .view
        .shell
        .thread("t3")
        .expect("the thread")
}

fn press(runtime: &mut Runtime<App>, button: &str) {
    runtime.click(button);
    settle(runtime);
}

#[test]
fn a_settled_thread_goes_at_once_and_older_news_does_not_bring_it_back() {
    let (mut runtime, list) = listed();
    press(&mut runtime, SETTLE);
    assert_eq!(kinds(&runtime), ["thread.settle"]);
    assert_eq!(t3(&runtime).section, Section::Settled);
    assert!(!t3(&runtime).pending, "it is on its way, it does not wait");

    // Something else happened before the server had it.
    news(&mut runtime, &list, 11, as_it_was);
    assert_eq!(t3(&runtime).section, Section::Settled);
    taken(&mut runtime, 13);
    assert_eq!(t3(&runtime).section, Section::Settled);
    news(&mut runtime, &list, 12, as_it_was);
    assert_eq!(t3(&runtime).section, Section::Settled);

    // As far as the command, and somebody else has taken it back since.
    news(&mut runtime, &list, 14, as_it_was);
    assert_eq!(t3(&runtime).section, Section::Active);
    assert_eq!(kinds(&runtime), ["thread.settle"]);
}

#[test]
fn news_that_is_as_far_as_the_command_before_its_answer_ends_it_with_the_answer() {
    let (mut runtime, list) = listed();
    press(&mut runtime, SETTLE);
    let settled = |row: &mut ThreadRow| *row = row.clone().settled();
    news(&mut runtime, &list, 13, settled);
    assert_eq!(t3(&runtime).section, Section::Settled);
    taken(&mut runtime, 13);
    assert_eq!(t3(&runtime).section, Section::Settled);
    news(&mut runtime, &list, 14, as_it_was);
    assert_eq!(t3(&runtime).section, Section::Active);
}

#[test]
fn a_whole_new_list_counts_also_when_the_servers_log_begins_anew() {
    let (mut runtime, mut list) = listed();
    press(&mut runtime, SETTLE);
    taken(&mut runtime, 13);
    Arc::make_mut(&mut list.shell).lists += 1;
    news(&mut runtime, &list, 2, as_it_was);
    assert_eq!(t3(&runtime).section, Section::Active);
}

#[test]
fn a_refused_settle_goes_back_and_is_said() {
    let (mut runtime, _) = listed();
    let order = ids(&runtime);
    press(&mut runtime, SETTLE);
    assert_ne!(ids(&runtime), order);
    let number = told(&runtime)[0].0;
    answer(&mut runtime, number, refused("", "It is busy."));
    assert_eq!(ids(&runtime), order);
    assert_eq!(t3(&runtime).section, Section::Active);
    assert_eq!(
        toasted(&runtime),
        toast("Failed to settle thread", "It is busy.")
    );
}

fn ids(runtime: &Runtime<App>) -> Vec<(String, Section)> {
    let rows = main_of(runtime).view.shell.threads.iter();
    rows.map(|row| (row.id.clone(), row.section)).collect()
}

#[test]
fn a_cut_line_makes_a_settle_wait_or_says_that_it_may_not_have_arrived() {
    // It never left this computer: it waits for the connection, as before.
    let (mut runtime, _) = listed();
    press(&mut runtime, SETTLE);
    let number = told(&runtime)[0].0;
    answer(&mut runtime, number, refused(NOT_REACHED, NOT_CONNECTED));
    assert_eq!(t3(&runtime).section, Section::Settled);
    assert!(t3(&runtime).pending);
    assert_eq!(toasted(&runtime), None);

    // It may have arrived: nothing is sent again, and the row is as the server last had it.
    let (mut runtime, list) = listed();
    press(&mut runtime, SETTLE);
    let number = told(&runtime)[0].0;
    answer(
        &mut runtime,
        number,
        refused(NOT_REACHED, "The line was cut."),
    );
    assert_eq!(t3(&runtime).section, Section::Active);
    assert_eq!(
        toasted(&runtime),
        toast("Failed to settle thread", "The line was cut.")
    );
    news(&mut runtime, &list, 14, as_it_was);
    assert_eq!(kinds(&runtime), ["thread.settle"]);
}

#[test]
fn a_second_press_before_the_answer_takes_the_first_one_back() {
    let (mut runtime, list) = listed();
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Pin");
    assert!(t3(&runtime).pinned);
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Unpin");
    assert!(!t3(&runtime).pinned);
    assert_eq!(kinds(&runtime), ["thread.pin", "thread.unpin"]);

    // The answer and the news of the first one do not show it again.
    let all = told(&runtime);
    answer(&mut runtime, all[0].0, Ok(json!({"sequence": 11})));
    news(&mut runtime, &list, 11, |row| row.pinned = true);
    assert!(!t3(&runtime).pinned);
    answer(&mut runtime, all[1].0, Ok(json!({"sequence": 12})));
    assert!(!t3(&runtime).pinned);
    news(&mut runtime, &list, 12, as_it_was);
    assert!(!t3(&runtime).pinned);
}

#[test]
fn undo_gives_the_row_back_at_once() {
    let (mut runtime, list) = listed();
    press(&mut runtime, SETTLE);
    let settle = told(&runtime)[0].0;
    answer(&mut runtime, settle, Ok(json!({"sequence": 11})));
    press(&mut runtime, "undo-last");
    assert_eq!(kinds(&runtime), ["thread.settle", "thread.unsettle"]);
    assert_eq!(t3(&runtime).section, Section::Active);
    // Older news: it is settled there still.
    let settled = |row: &mut ThreadRow| *row = row.clone().settled();
    news(&mut runtime, &list, 11, settled);
    assert_eq!(t3(&runtime).section, Section::Active);
}

#[test]
fn a_snooze_and_a_wake_show_at_once() {
    let (mut runtime, _) = listed();
    runtime.update(|app, _| app.main_mut().expect("a screen").snoozed_open = Some(true));
    settle(&mut runtime);
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Snooze");
    choose(&mut runtime, "In 1 hour");
    assert_eq!(t3(&runtime).section, Section::Snoozed);
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Wake");
    assert_eq!(t3(&runtime).section, Section::Active);
    assert_eq!(t3(&runtime).state, ThreadState::Idle);
    assert_eq!(kinds(&runtime), ["thread.snooze", "thread.unsnooze"]);
}

#[test]
fn a_new_name_shows_at_once_and_the_old_one_comes_back_when_it_is_refused() {
    let (mut runtime, list) = listed();
    let was = t3(&runtime).title.clone();
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Rename…");
    enter(&mut runtime, "Winter lamps");
    settle(&mut runtime);
    assert_eq!(t3(&runtime).title, "Winter lamps");
    news(&mut runtime, &list, 11, as_it_was);
    assert_eq!(t3(&runtime).title, "Winter lamps");
    let number = told(&runtime)[0].0;
    answer(&mut runtime, number, refused("", "No."));
    assert_eq!(t3(&runtime).title, was);
}

#[test]
fn an_archived_thread_is_drawn_no_more_and_is_there_again_when_it_is_refused() {
    let (mut runtime, _) = listed();
    let drawn = |runtime: &Runtime<App>| runtime.find("t3/card").is_some();
    assert!(drawn(&runtime));
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Archive");
    assert_eq!(kinds(&runtime), ["thread.archive"]);
    assert!(!drawn(&runtime));
    let number = told(&runtime)[0].0;
    answer(&mut runtime, number, refused("", "It is busy."));
    assert!(drawn(&runtime));
    assert_eq!(
        toasted(&runtime),
        toast("Failed to archive thread", "It is busy.")
    );
}

#[test]
fn an_answer_counts_as_unread_at_once() {
    let (mut runtime, list) = listed();
    let seen = |row: &mut ThreadRow| {
        let done = scenes::NOW - 60_000;
        row.run.completed = Some(done);
        row.marks.completed = Some(iso(done));
        row.marks.visited = Some(iso(done + 1_000));
        row.can_mark_unread = true;
    };
    news(&mut runtime, &list, 11, seen);
    assert_eq!(t3(&runtime).state, ThreadState::Idle);
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Mark unread");
    assert_eq!(kinds(&runtime), ["thread.mark-unread"]);
    assert_eq!(t3(&runtime).state, ThreadState::Completed);
    // It is not read again by the news alone.
    news(&mut runtime, &list, 12, seen);
    assert_eq!(t3(&runtime).state, ThreadState::Completed);
    let number = told(&runtime)[0].0;
    answer(&mut runtime, number, refused("", "No."));
    assert_eq!(t3(&runtime).state, ThreadState::Idle);
}

#[test]
fn without_a_connection_nothing_is_shown_as_done() {
    let (mut runtime, mut list) = listed();
    list.connection = Connection::Waiting {
        failures: 1,
        reason: "The server did not answer".into(),
    };
    runtime.update(|app, _| app.main_mut().expect("a screen").show_at_once(list));
    settle(&mut runtime);
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Pin");
    assert!(!t3(&runtime).pinned);
}

#[test]
fn an_undo_sends_no_time_that_was_guessed_here() {
    let (mut runtime, list) = listed();
    news(&mut runtime, &list, 11, |row| *row = row.clone().settled());
    runtime.update(|app, _| app.main_mut().expect("a screen").settled_open = Some(true));
    settle(&mut runtime);
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Un-settle");
    assert!(t3(&runtime).unsettled_at.is_some(), "a guess of when");
    right_click(&mut runtime, "t3");
    choose(&mut runtime, "Settle");
    let all = told(&runtime);
    answer(&mut runtime, all[0].0, Ok(json!({"sequence": 12})));
    answer(&mut runtime, all[1].0, Ok(json!({"sequence": 13})));
    press(&mut runtime, "undo-last");
    let sent = actions(&runtime)
        .iter()
        .rev()
        .find_map(|action| match action {
            Action::Call { call, .. } if call.payload["type"] == "thread.unsettle" => {
                Some(call.payload.clone())
            }
            _ => None,
        });
    let sent = sent.expect("an un-settle");
    assert_eq!(kinds(&runtime).len(), 3);
    assert_eq!(sent.get("restoreUnsettledAt"), None, "{sent}");
}

/// `t3` is settled, and before its answer `thread` is let go above `onto`. Also what the list said
/// then that letting go does besides.
fn dragged_before_the_answer(thread: &str, onto: &str) -> (Runtime<App>, View, Option<Verb>) {
    let (mut runtime, list) = listed();
    press(&mut runtime, SETTLE);
    assert!(!is_above(&runtime, thread, onto));
    let [x, y, _, h] = row_of(&runtime, thread);
    let to = [x + 40.0, row_of(&runtime, onto)[1] + 8.0];
    hold(&mut runtime, [x + 40.0, y + h / 2.0], to);
    let verb = runtime.state.drop_verb();
    runtime.pointer_up(to[0], to[1]);
    settle(&mut runtime);
    assert!(
        is_above(&runtime, thread, onto),
        "it stands there when let go"
    );
    let all = kinds(&runtime);
    assert_eq!(all, ["thread.settle"], "told after the answer alone");
    (runtime, list, verb)
}

fn is_above(runtime: &Runtime<App>, one: &str, other: &str) -> bool {
    row_of(runtime, one)[1] < row_of(runtime, other)[1]
}

#[test]
fn a_row_dragged_before_the_answer_of_another_is_told_after_it() {
    // `t1` is pinned: what is let go between it and `t2` is pinned too, and the list says so.
    for (thread, onto, over, verb, command) in [
        ("t5", "t4", "t2", None, "thread.active.reorder"),
        ("t4", "t2", "t1", Some(Verb::Pin), "thread.pin"),
    ] {
        let stands = |runtime: &Runtime<App>| {
            assert!(is_above(runtime, over, thread) && is_above(runtime, thread, onto));
            let row = main_of(runtime).view.shell.thread(thread);
            row.expect("the thread").pinned
        };
        let (mut runtime, list, said) = dragged_before_the_answer(thread, onto);
        assert_eq!(said, verb, "{thread}");
        stands(&runtime);
        taken(&mut runtime, 13);
        assert_eq!(kinds(&runtime).len(), 1, "the list is not that far yet");
        let settled = |row: &mut ThreadRow| *row = row.clone().settled();
        news(&mut runtime, &list, 13, settled);
        assert_eq!(kinds(&runtime)[1], command);
        assert_eq!(stands(&runtime), verb.is_some());

        // A refusal is an answer too: the other goes back, and this one goes where it was let go.
        let (mut runtime, _, said) = dragged_before_the_answer(thread, onto);
        assert_eq!(said, verb, "{thread}");
        let number = told(&runtime)[0].0;
        answer(&mut runtime, number, refused("", "It is busy."));
        assert_eq!(t3(&runtime).section, Section::Active);
        assert_eq!(kinds(&runtime)[1], command);
        assert_eq!(stands(&runtime), verb.is_some());
    }
}

#[test]
fn a_press_on_the_dragged_row_counts_and_not_the_drop_before_it() {
    let (mut runtime, ..) = dragged_before_the_answer("t5", "t4");
    press(&mut runtime, "t5/card/row-buttons/row-settle");
    for (number, _) in told(&runtime) {
        answer(&mut runtime, number, refused("", "It is busy."));
    }
    assert_eq!(kinds(&runtime), ["thread.settle", "thread.settle"]);
    assert!(!is_above(&runtime, "t5", "t4"));
}

#[test]
fn the_keyboard_goes_to_the_next_row_when_its_own_leaves_with_the_press() {
    let (mut runtime, _) = listed();
    runtime.update(|_, tx| tx.focus_in("t3", "row-settle", true));
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(kinds(&runtime), ["thread.settle"]);
    let held = runtime.elements().into_iter().find(|one| one.focused);
    let held = held.expect("something has the keyboard").path;
    assert!(held.ends_with("t4/card"), "{held}");
    // And its Menu key opens the menu of that row.
    runtime.key(KeyEvent::from(Key::ContextMenu));
    settle(&mut runtime);
    choose(&mut runtime, "Settle");
    let sent = actions(&runtime).iter().rev().find_map(|one| match one {
        Action::Call { call, .. } if call.payload["type"] == "thread.settle" => {
            Some(call.payload["threadId"].clone())
        }
        _ => None,
    });
    assert_eq!(sent, Some(json!("t4")));
}

#[test]
fn several_that_are_pressed_together_show_together() {
    let (mut runtime, _) = listed();
    pick(&mut runtime, "t4");
    pick(&mut runtime, "t3");
    let picked = main_of(&runtime).picked().len();
    assert!(picked > 1);
    right_click(&mut runtime, "t3");
    choose(&mut runtime, &format!("Settle ({picked})"));
    let sent = told(&runtime);
    assert_eq!(sent.len(), picked);
    let settled = |runtime: &Runtime<App>| {
        let rows = main_of(runtime).view.shell.threads.iter();
        rows.filter(|row| row.section == Section::Settled).count()
    };
    let all = settled(&runtime);
    assert!(all >= picked);
    // One that is refused goes back alone.
    answer(&mut runtime, sent[0].0, refused("", "It is busy."));
    assert_eq!(settled(&runtime), all - 1);
}

#[test]
fn a_thread_of_a_linked_machine_shows_at_once_too() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, link_a) = serve(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, _) = pair_both(&store, &link_a, &link_b);
    let mut runtime = started(&store);
    // The second one is shown; the first thread is of the machine beside it.
    let beside = |runtime: &Runtime<App>| {
        let main = runtime.state.machines.parked(&id_a)?;
        let own = Arc::ptr_eq(main.server_shell(), &main.view.shell);
        Some((own, main.view.shell.thread("one")?.pinned))
    };
    until(&mut runtime, "both machines are connected", |runtime| {
        let live = |main: &talia_native::app::Main| {
            matches!(main.view.connection, Connection::Connected { .. })
                && main.view.shell.loaded
                && !main.view.shell.copied
        };
        // Until it has a server the app has no main screen.
        runtime.state.main().is_some_and(live)
            && runtime.state.machines.parked(&id_a).is_some_and(live)
            && beside(runtime) == Some((true, false))
            && runtime.find("one/card").is_some()
    });
    settle(&mut runtime);
    a.freeze();
    right_click(&mut runtime, "one");
    choose(&mut runtime, "Pin");
    assert_eq!(beside(&runtime), Some((false, true)), "before its answer");
    a.go_on();
    let shown = main_of(&runtime);
    assert!(shown.view.shell.thread("one").is_none());
    until(&mut runtime, "that machine's own list says so", |runtime| {
        beside(runtime) == Some((true, true))
    });
    drop(runtime);
    tokio.block_on(async {
        a.kill().await;
        b.kill().await;
    });
}

/// What is shown of the only thread, before the server has answered and when its list is that far.
fn shown_and_landed(
    runtime: &mut Runtime<App>,
    server: &Server,
    press: impl FnOnce(&mut Runtime<App>, &str),
) {
    let seen = |runtime: &Runtime<App>| {
        let row = &main_of(runtime).view.shell.threads[0];
        (
            (row.section, row.state, row.settled),
            (row.pinned, row.pin_key.clone(), row.title.clone()),
        )
    };
    let own = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        Arc::ptr_eq(main.server_shell(), &main.view.shell)
    };
    until(runtime, "a list without anything over it", own);
    settle(runtime);
    let (before, id) = (
        seen(runtime),
        main_of(runtime).view.shell.threads[0].id.clone(),
    );
    server.freeze();
    press(runtime, &id);
    assert!(!own(runtime), "the server cannot have answered");
    server.go_on();
    let shown = seen(runtime);
    assert_ne!(shown, before);
    until(runtime, "the server's own list", own);
    assert_eq!(seen(runtime), shown);
}

#[test]
fn what_is_shown_at_once_is_what_a_real_server_makes_of_it() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (mut runtime, server, _) = on_a_real_server(&tokio, &home);
    runtime.click("new-thread");
    crate::take_the_current(&mut runtime);
    until(&mut runtime, "what to run it with", |runtime| {
        let selection = main_of(runtime).selection();
        selection.is_some_and(|one| !one.model.is_empty())
    });
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "a finished turn that was seen", |runtime| {
        let row = main_of(runtime).thread_row();
        row.is_some_and(|row| {
            row.can_mark_unread
                && !row.retitling
                && row.marks.visited.as_ref() >= row.marks.completed.as_ref()
        })
    });
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        (main.snoozed_open, main.settled_open) = (Some(true), Some(true));
    });
    settle(&mut runtime);
    for words in [
        &["Pin"][..],
        &["Unpin"],
        &["Mark unread"],
        &["Settle"],
        &["Un-settle"],
        &["Pin"],
        &["Snooze", "In 1 hour"],
        &["Wake"],
        &["Settle"],
        &["Pin"],
    ] {
        shown_and_landed(&mut runtime, &server, |runtime, id| {
            right_click(runtime, id);
            for word in words {
                choose(runtime, word);
            }
        });
    }
    shown_and_landed(&mut runtime, &server, |runtime, id| {
        right_click(runtime, id);
        choose(runtime, "Rename…");
        enter(runtime, "Winter lamps");
        settle(runtime);
    });
    drop(runtime);
    tokio.block_on(server.kill());
}
