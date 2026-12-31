//! Two threads side by side: what is asked, pressed and said in one leaves the other alone.

use std::sync::Arc;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::browser::Area;
use talia_native::app::conversation::Loaded;
use talia_native::app::right::Surface;
use talia_native::app::{App, Main, PaneId, Server};
use talia_native::viewer_scenes::serve;
use talia_native::{SIZE, host_with, rewind_scenes};
use talia_native_client::browser::stream::Seen;
use talia_native_client::browser_files::Job;
use talia_native_client::tabs::Direction;
use talia_native_client::thread::ThreadView;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::{Action, Call, Event, Refusal, Store};
use talia_native_testing::{Home, Server as Talia};

use crate::conversation::{sent_in, twelve_pictures};
use crate::server::{now, until};
use crate::tabs::answer_last;
use crate::window::{actions, main_of, stops_of, toasted};
use crate::{FRAME, scene, settle};

pub(crate) fn main_mut(runtime: &mut Runtime<App>) -> &mut Main {
    runtime.state.main_mut().expect("the main screen")
}

/// The pane with t1, which has the keyboard, and the one with t3.
pub(crate) fn both(runtime: &Runtime<App>) -> (PaneId, PaneId) {
    let main = main_of(runtime);
    let pane = |thread| main.pane_of(thread).expect("a pane");
    assert_eq!(main.thread_id(), Some("t1"));
    (pane("t1"), pane("t3"))
}

/// Presses what has this path in a pane, which gets the keyboard with it.
pub(crate) fn press(runtime: &mut Runtime<App>, pane: PaneId, path: &str) {
    let path = path_in(runtime, pane, path).unwrap_or_else(|| panic!("there is no {path}"));
    runtime.click(&path);
    settle(runtime);
}

pub(crate) fn path_in(runtime: &Runtime<App>, pane: PaneId, path: &str) -> Option<String> {
    let place = main_of(runtime).pane_ref(pane)?.place();
    let (inside, end) = (format!("pane:{place}/"), format!("/{path}"));
    // As the window looks for a path: what has no name is left out.
    let named = |full: &str| -> String {
        let parts = full.split('/').filter(|part| !part.starts_with('#'));
        parts.collect::<Vec<_>>().join("/")
    };
    let elements = runtime.elements();
    let is_it = |found: &&str| found.contains(&inside) && named(found).ends_with(&end);
    { elements.iter().map(|one| &*one.path) }
        .find(is_it)
        .map(str::to_owned)
}

fn notice(runtime: &Runtime<App>, pane: PaneId) -> Option<&str> {
    main_of(runtime).pane_ref(pane)?.notice.as_deref()
}

/// Asks the server something from a pane, whose refusal is said at its field.
fn ask(runtime: &mut Runtime<App>, pane: PaneId) -> u64 {
    let asked = main_mut(runtime).in_pane(pane, |main| {
        main.call(Call::read("server.getConfig", json!({})), |main, answer| {
            main.notice = answer.err().map(|refusal| refusal.text);
        });
    });
    asked.expect("the pane");
    let Some(Action::Call { number, .. }) = actions(runtime).last() else {
        panic!("nothing was asked");
    };
    *number
}

fn refuse(runtime: &mut Runtime<App>, number: u64) {
    let refusal = Refusal {
        tag: String::new(),
        text: "It is refused.".to_owned(),
    };
    main_mut(runtime).heard(Event::Answered {
        number,
        answer: Err(refusal),
    });
    settle(runtime);
}

#[test]
fn an_answer_changes_the_pane_that_asked() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    let number = ask(&mut runtime, right);
    refuse(&mut runtime, number);
    assert_eq!(notice(&runtime, right), Some("It is refused."));
    assert_eq!(notice(&runtime, left), None);
    // The keyboard is where it was.
    assert_eq!(main_of(&runtime).pane(), left);
}

#[test]
fn an_answer_for_a_closed_pane_changes_no_other() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    let number = ask(&mut runtime, right);
    main_mut(&mut runtime).in_pane(right, |main| {
        main.close_shown_tab();
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).panes(), [left]);
    refuse(&mut runtime, number);
    assert_eq!(notice(&runtime, left), None);
    let title = "May I delete the old tide tables?".to_owned();
    let said = Some(("It is refused.".to_owned(), title));
    assert_eq!(toasted(&runtime), said);
}

/// Both panes ask for the pictures on their screen, whichever has the keyboard, and what comes for
/// one that is gone leaves the other's alone.
#[test]
fn a_picture_that_comes_for_a_closed_pane_leaves_the_others_to_theirs() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    let main = main_mut(&mut runtime);
    let sent = sent_in(main.view.thread.as_ref().expect("t1"));
    let mut view = main.view.clone();
    let beside = Arc::make_mut(&mut view.beside);
    let thread = &mut beside.get_mut("t3").expect("t3").thread;
    Arc::make_mut(thread).items = twelve_pictures(&sent, "right").into();
    let thread = view.thread.as_mut().expect("t1");
    Arc::make_mut(thread).items = twelve_pictures(&sent, "left").into();
    main.show_at_once(view);
    settle(&mut runtime);
    let asked = |runtime: &Runtime<App>, pane| {
        let asked = main_of(runtime).with_pane(pane, |main| {
            let all = main.sent_pictures().iter();
            let mut asked: Vec<String> = { all }
                .filter(|(_, one)| matches!(one, Loaded::Loading))
                .map(|(id, _)| id.clone())
                .collect();
            asked.sort_unstable();
            asked
        });
        asked.expect("the pane")
    };
    let of_left = asked(&runtime, left);
    assert!(of_left.contains(&"left-11".to_owned()), "{of_left:?}");
    assert!(!of_left.contains(&"left-0".to_owned()), "{of_left:?}");
    let of_right = asked(&runtime, right);
    assert!(of_right.contains(&"right-11".to_owned()), "{of_right:?}");

    let main = main_mut(&mut runtime);
    main.in_pane(right, |main| {
        main.close_shown_tab();
    });
    assert_eq!(main.panes(), [left]);
    serve(main);
    settle(&mut runtime);
    let all = main_of(&runtime).sent_pictures();
    assert!(all.keys().all(|id| id.starts_with("left-")));
    for id in of_left {
        assert!(matches!(all.get(&id), Some(Loaded::Ready(_))), "{id}");
    }
}

/// An archived thread is in no list, so the server is asked first; the answer belongs to the pane
/// that asked, and the prompt to the linked thread.
#[test]
fn a_prompt_for_an_archived_thread_goes_into_the_pane_that_has_it() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    runtime.state.machines.current = Some("here".to_owned());
    main_mut(&mut runtime).set_config(&json!({"settings": {}}));
    let shell = Arc::make_mut(&mut main_mut(&mut runtime).view.shell);
    shell.threads.retain(|one| one.id != "t3");
    runtime.update(|app, tx| {
        let link = "talia://threads/here/t3?prompt=Trim%20it".to_owned();
        app.open_link(link, tx).expect("taken");
    });
    settle(&mut runtime);
    let number = actions(&runtime).iter().rev().find_map(|one| match one {
        Action::Call { number, call } if call.method == "orchestration.getThreadLinkMetadata" => {
            Some(*number)
        }
        _ => None,
    });
    main_mut(&mut runtime).heard(Event::Answered {
        number: number.expect("the server is asked"),
        answer: Ok(json!({"t3": {"title": "Old wicks"}})),
    });
    settle(&mut runtime);
    let words = |pane| main_of(&runtime).with_pane(pane, Main::draft_words);
    assert_eq!(words(right).as_deref(), Some("Trim it"));
    assert_eq!(words(left).as_deref(), Some(""));
    assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
}

#[test]
fn a_message_that_did_not_go_comes_back_to_its_thread() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    main_mut(&mut runtime).in_pane(right, |main| {
        main.draft.insert("Only the ones of 2019");
    });
    settle(&mut runtime);
    press(&mut runtime, right, "send");
    let Some(Action::Send { thread, message }) = actions(&runtime).last().cloned() else {
        panic!("nothing was sent");
    };
    assert_eq!(thread, "t3");
    main_mut(&mut runtime).in_pane(right, |main| {
        main.close_shown_tab();
    });
    main_mut(&mut runtime).heard(Event::NotSent {
        thread,
        message,
        reason: "Not connected.".to_owned(),
        maybe_arrived: false,
    });
    settle(&mut runtime);
    assert_eq!(&*main_of(&runtime).draft.text, "");
    assert_eq!(notice(&runtime, left), None);
    main_mut(&mut runtime).open_thread("t3");
    assert_eq!(&*main_of(&runtime).draft.text, "Only the ones of 2019");
}

#[test]
fn an_answer_that_comes_after_another_thread_was_opened_there_says_whose_it_is() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    let number = ask(&mut runtime, right);
    main_mut(&mut runtime).in_pane(right, |main| main.open_thread("t4"));
    refuse(&mut runtime, number);
    assert_eq!(notice(&runtime, right), None);
    assert_eq!(notice(&runtime, left), None);
    let (_, thread) = toasted(&runtime).expect("a message");
    assert_eq!(thread, "May I delete the old tide tables?");
}

#[test]
fn a_thread_is_never_in_two_panes() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    main_mut(&mut runtime).open_thread("t3");
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!((main.pane(), main.thread_id()), (right, Some("t3")));
    let shown = main.pane_ref(left).and_then(|pane| pane.thread());
    assert_eq!(shown, Some("t1"));
}

#[test]
fn what_is_typed_stays_in_its_pane() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    press(&mut runtime, right, "message");
    runtime.key(KeyEvent::from(Key::Text("right".to_owned())));
    press(&mut runtime, left, "message");
    runtime.key(KeyEvent::from(Key::Text("left".to_owned())));
    settle(&mut runtime);
    let written = |pane| &*main_of(&runtime).pane_ref(pane).expect("a pane").draft.text;
    assert_eq!((written(left), written(right)), ("left", "right"));
}

#[test]
fn stop_is_for_the_turn_of_its_pane() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    assert_eq!(path_in(&runtime, left, "stop"), None);
    press(&mut runtime, right, "stop");
    assert_eq!(stops_of(&runtime, "t3").len(), 1);
}

#[test]
fn an_approval_is_answered_in_its_pane() {
    for button in ["approve", "decline"] {
        let mut runtime = scene("beside-approval");
        let (_, right) = both(&runtime);
        crate::stands(&mut runtime);
        press(&mut runtime, right, button);
        let answered = actions(&runtime).iter().rev();
        let said = answered.map(|action| format!("{action:?}"));
        let said: Vec<_> = said.filter(|action| action.contains("\"t3\"")).collect();
        assert!(
            said.iter().any(|action| action.contains("\"delete\"")),
            "{button}: {said:?}"
        );
    }
}

#[test]
fn a_question_is_answered_in_its_pane() {
    let mut runtime = scene("beside-question");
    let (left, right) = both(&runtime);
    crate::stands(&mut runtime);
    press(&mut runtime, right, "choice:1");
    // It goes on to the next question by itself, also while the keyboard is elsewhere.
    let main = main_mut(&mut runtime);
    assert!(main.in_pane(right, |main| main.advance()).is_some());
    settle(&mut runtime);
    crate::stands(&mut runtime);
    press(&mut runtime, right, "choice:0");
    assert!(path_in(&runtime, left, "choice:0").is_none());
    press(&mut runtime, right, "answer");
    let last = actions(&runtime).last();
    assert!(format!("{last:?}").contains("\"t3\""), "{last:?}");
}

#[test]
fn what_is_opened_beside_leaves_the_rows_of_the_other() {
    let mut runtime = scene("beside-approval");
    let (left, right) = both(&runtime);
    // A row is drawn again when its version is another one.
    let versions = |runtime: &Runtime<App>, pane| -> Vec<u64> {
        let pane = main_of(runtime).pane_ref(pane).expect("a pane");
        pane.rows.iter().map(|entry| entry.version).collect()
    };
    let before = versions(&runtime, left);
    let count = versions(&runtime, right).len();
    // An answer that streams on the right.
    let main = main_mut(&mut runtime);
    let mut view = main.view.clone();
    let mut beside = (*view.beside).clone();
    let one = beside.get_mut("t3").expect("the right thread");
    let thread = std::sync::Arc::make_mut(&mut one.thread);
    thread.items = thread.items[..thread.items.len() - 1].into();
    view.beside = beside.into();
    main.show_at_once(view);
    settle(&mut runtime);
    assert_eq!(versions(&runtime, left), before);
    assert_ne!(versions(&runtime, right).len(), count);
    assert_eq!(path_in(&runtime, right, "approve"), None);
}

#[test]
fn a_closed_pane_leaves_the_other_with_the_keyboard() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    main_mut(&mut runtime).focus_pane(right);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).thread_id(), Some("t3"));
    main_mut(&mut runtime).draft.insert("later");
    main_mut(&mut runtime).close_shown_tab();
    settle(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!((main.pane(), main.thread_id()), (left, Some("t1")));
    assert_eq!(&*main.draft.text, "");
    // What was written comes back with the thread, in a pane of its own.
    main_mut(&mut runtime).open_beside("t3", Direction::Right);
    settle(&mut runtime);
    assert_eq!(&*main_of(&runtime).draft.text, "later");
    assert_eq!(main_of(&runtime).panes().len(), 2);
}

#[test]
fn what_waits_for_a_second_press_ends_with_the_keyboard() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    main_mut(&mut runtime).toggle_git_menu();
    assert!(main_of(&runtime).commits.menu);
    press(&mut runtime, right, "message");
    assert_eq!(main_of(&runtime).pane(), right);
    assert!(!main_of(&runtime).commits.menu);
    main_mut(&mut runtime).focus_pane(left);
    assert!(!main_of(&runtime).commits.menu);
}

#[test]
fn a_thread_that_is_archived_or_gone_takes_its_pane_along() {
    for archived in [true, false] {
        let mut runtime = scene("beside-two");
        let (left, right) = both(&runtime);
        assert_eq!(main_of(&runtime).panes().len(), 3);
        if archived {
            // From the list, while the keyboard is on the left.
            main_mut(&mut runtime).row_action("t3", RowAction::Archive);
            answer_last(&mut runtime);
        } else {
            let main = main_mut(&mut runtime);
            let mut view = main.view.clone();
            let mut shell = (*view.shell).clone();
            shell.threads.retain(|row| row.id != "t3");
            view.shell = shell.into();
            main.show_at_once(view);
        }
        settle(&mut runtime);
        let main = main_of(&runtime);
        assert_eq!(main.panes().len(), 2, "{archived}");
        assert!(main.pane_ref(right).is_none(), "{archived}");
        assert_eq!((main.pane(), main.thread_id()), (left, Some("t1")));
        assert!(main.pane_of("t4").is_some());
    }
}

#[test]
fn archiving_the_thread_with_the_keyboard_gives_it_to_the_other() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    main_mut(&mut runtime).row_action("t1", RowAction::Archive);
    answer_last(&mut runtime);
    let main = main_of(&runtime);
    assert_eq!(main.panes(), [right]);
    assert!(main.pane_ref(left).is_none());
    assert_eq!(main.thread_id(), Some("t3"));
}

#[test]
fn both_threads_and_what_is_written_in_each_are_there_after_a_restart() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session) = tokio.block_on(async {
        let server = Talia::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        for (id, title) in [("one", "First"), ("two", "Second")] {
            server.create_thread(&session, id, title).await;
        }
        (server, session)
    });
    let store = Store::in_home(&home.path().join("home"));
    store.save(&session).expect("a session");
    let start = || {
        let host = host_with(store.clone(), now);
        host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0))
    };
    // Loaded in both, so the client follows both.
    let shows = |runtime: &Runtime<App>, thread: &str| {
        let main = runtime.state.main();
        main.is_some_and(|main| {
            let pane = main.pane_of(thread);
            pane.is_some_and(|pane| {
                main.with_pane(pane, |main| main.thread().is_some()) == Some(true)
            })
        })
    };
    let mut runtime = start();
    until(&mut runtime, "a thread", |runtime| {
        shows(runtime, "one") || shows(runtime, "two")
    });
    let main = main_mut(&mut runtime);
    main.open_row("one");
    main.open_beside("two", Direction::Right);
    main.draft.insert("for the second");
    let left = main.pane_of("one").expect("a pane");
    main.in_pane(left, |main| main.draft.insert("for the first"));
    until(&mut runtime, "both threads", |runtime| {
        shows(runtime, "one") && shows(runtime, "two")
    });
    runtime.frame(FRAME);
    drop(runtime);

    let mut runtime = start();
    until(&mut runtime, "both threads again", |runtime| {
        shows(runtime, "one") && shows(runtime, "two")
    });
    let main = main_of(&runtime);
    assert_eq!(main.thread_id(), Some("two"));
    let written = |thread: &str| {
        let pane = main.pane_of(thread).and_then(|pane| main.pane_ref(pane));
        pane.expect("a pane").draft.text.to_string()
    };
    assert_eq!(
        (written("one"), written("two")),
        ("for the first".to_owned(), "for the second".to_owned())
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn a_file_of_the_other_pane_is_neither_read_nor_written_with_every_news() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    let main = main_mut(&mut runtime);
    main.in_pane(left, |main| {
        main.open_surface(Surface::File("a.txt".into()))
    });
    main.in_pane(right, |main| {
        main.open_surface(Surface::File("b.txt".into()))
    });
    let read = |runtime: &Runtime<App>| {
        let read = |action: &Action| match action {
            Action::Call { call, .. } if call.method == "projects.readFile" => {
                Some(call.payload["relativePath"].as_str()?.to_owned())
            }
            _ => None,
        };
        actions(runtime).iter().filter_map(read).collect::<Vec<_>>()
    };
    assert_eq!(read(&runtime), ["a.txt", "b.txt"]);
    for _ in 0..3 {
        let view = main_of(&runtime).view.clone();
        main_mut(&mut runtime).show_at_once(view);
        settle(&mut runtime);
    }
    assert_eq!(read(&runtime), ["a.txt", "b.txt"]);
    // Its pane getting the keyboard is no reason either.
    main_mut(&mut runtime).focus_pane(right);
    settle(&mut runtime);
    assert_eq!(read(&runtime), ["a.txt", "b.txt"]);
}

/// The thread on the right has two finished turns and can go back.
fn with_turns(runtime: &mut Runtime<App>) -> (PaneId, PaneId) {
    let panes = both(runtime);
    let mut thread = rewind_scenes::thread();
    "t3".clone_into(&mut thread.id);
    let facts = Arc::make_mut(&mut thread.rewind);
    "t3".clone_into(&mut facts.thread.id);
    facts.agents[0].app_thread_id = Some("t3".to_owned());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"providers": [{"instanceId": "claudeAgent"}]}));
    });
    show_right(runtime, thread);
    panes
}

/// The server's next word about the thread on the right, which is idle.
fn show_right(runtime: &mut Runtime<App>, thread: ThreadView) {
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let idle = view.shell.thread("t1").expect("t1").state;
        let shell = Arc::make_mut(&mut view.shell);
        for row in &mut shell.threads {
            if row.id == "t3" {
                Arc::make_mut(row).state = idle;
            }
        }
        let beside = Arc::make_mut(&mut view.beside);
        beside.get_mut("t3").expect("t3").thread = Arc::new(thread);
        main.show_at_once(view);
    });
    settle(runtime);
}

#[test]
fn a_thread_goes_back_in_its_pane_and_leaves_the_keyboard_where_it_is() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = with_turns(&mut runtime);
    press(&mut runtime, right, "again/sent/buttons/edit-from-here");
    // Not as the second press of a double one.
    runtime.frame(1.0);
    runtime.click("rewind-keep");
    settle(&mut runtime);
    let Some(Action::Call { number, call }) = actions(&runtime).last().cloned() else {
        panic!("nothing was asked");
    };
    assert_eq!(call.payload["type"], "checkpoint.rollback");
    assert_eq!(call.payload["threadId"], "t3");
    // The user goes on in the other thread meanwhile.
    press(&mut runtime, left, "message");
    let answer = Ok(json!({"sequence": 1}));
    main_mut(&mut runtime).heard(Event::Answered { number, answer });
    let mut thread = (*main_of(&runtime).view.beside["t3"].thread).clone();
    let facts = Arc::make_mut(&mut thread.rewind);
    "rolled_back".clone_into(&mut facts.runs[1].status);
    facts.agents[0].last_run_ordinal = Some(1);
    thread.items = thread.items.iter().take(2).cloned().collect();
    show_right(&mut runtime, thread);
    let main = main_of(&runtime);
    let words = |pane| &*main.pane_ref(pane).expect("a pane").draft.text;
    assert_eq!(words(right), "Start it with the first reading.");
    assert_eq!(words(left), "");
    assert_eq!(main.pane(), left);
}

#[test]
fn the_question_before_going_back_ends_when_another_pane_gets_the_keyboard() {
    let mut runtime = scene("beside-streaming");
    let (_, right) = with_turns(&mut runtime);
    main_mut(&mut runtime).focus_pane(right);
    settle(&mut runtime);
    press(&mut runtime, right, "again/sent/buttons/edit-from-here");
    assert!(main_of(&runtime).rewind_question().is_some());
    main_mut(&mut runtime).open_thread("t1");
    assert!(main_of(&runtime).rewind_question().is_none());
}

#[test]
fn a_mark_in_the_list_opens_beside_the_thread_it_is_of() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    let main = main_mut(&mut runtime);
    main.hear_terminals(&json!({"type": "upsert", "terminal": {
        "threadId": "t3", "terminalId": "term-1", "label": "cargo", "hasRunningSubprocess": true,
    }}));
    main.open_row_terminal("t3");
    settle(&mut runtime);
    let main = main_of(&runtime);
    // In a pane of its own below the conversation, which stays where it is.
    assert_eq!(main.panes().len(), 3);
    assert_eq!(main.pane_columns().len(), 2);
    let below = main.pane();
    assert!(below != left && below != right);
    let shown = (main.thread_id(), main.held_terminal());
    assert_eq!(shown, (Some("t3"), Some("term-1")));
    let of = |pane| main.with_pane(pane, |main| main.thread_id().map(str::to_owned));
    assert_eq!(of(right).flatten().as_deref(), Some("t3"));
}

/// A page of the server's browser beside both threads: the pane of each, and its socket.
pub(crate) fn with_pages(runtime: &mut Runtime<App>) -> [(PaneId, u64); 2] {
    let (left, right) = both(runtime);
    let main = main_mut(runtime);
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["serverBrowser"] = json!(true);
    main.set_config(&config);
    main.sync_browser();
    let sockets = [(right, "t3"), (left, "t1")].map(|(pane, thread)| {
        let main = main_mut(runtime);
        let Server::Scripted(sent) = &main.server else {
            panic!("a scripted server");
        };
        let listed = sent.iter().rev().find_map(|action| match action {
            Action::Call { number, call }
                if call.method == "preview.list" && call.payload["threadId"] == thread =>
            {
                Some(*number)
            }
            _ => None,
        });
        let number = listed.expect("the thread's tabs were asked for");
        let status = json!({"_tag": "Success", "url": "http://localhost:5173/", "title": "Beacon"});
        let answer = Ok(json!({"serverEpoch": "one", "revision": 1, "sessions": [{
            "tabId": "tab-1", "runtime": "server", "navStatus": status,
            "canGoBack": false, "canGoForward": false,
        }]}));
        main.heard(Event::Answered { number, answer });
        main.in_pane(pane, |main| {
            let area = Area {
                width: 500.0,
                height: 600.0,
                scale: 1.0,
            };
            main.browser_area(area, 0);
            main.open_surface(Surface::Browser("tab-1".to_owned()));
        });
        // The side panel is of one thread alone.
        crate::beside::panel_to_tabs(main);
        settle(runtime);
        let watched = actions(runtime)
            .iter()
            .rev()
            .find_map(|action| match action {
                Action::Watch { number, .. } => Some(*number),
                _ => None,
            });
        let main = main_of(runtime);
        let mut panes = main.panes().into_iter();
        let page = panes.find(|pane| {
            let its = |main: &Main| main.surface().is_some() && main.thread_id() == Some(thread);
            main.with_pane(*pane, its) == Some(true)
        });
        (page.expect("a page's pane"), watched.expect("a socket"))
    });
    for (_, number) in sockets {
        for seen in [
            Seen::Open,
            Seen::Said(json!({"type": "control", "controller": "you", "canOperate": true})),
        ] {
            main_mut(runtime).heard(Event::Seen { number, seen });
        }
    }
    settle(runtime);
    let [right, left] = sockets;
    [left, right]
}

fn says(runtime: &mut Runtime<App>, number: u64, message: serde_json::Value) {
    let seen = Seen::Said(message);
    main_mut(runtime).heard(Event::Seen { number, seen });
    settle(runtime);
}

#[test]
fn files_chosen_for_a_pane_go_to_its_page_after_the_keyboard_left() {
    let mut runtime = scene("beside-streaming");
    let [(left, socket), (right, _)] = with_pages(&mut runtime);
    says(
        &mut runtime,
        socket,
        json!({"type": "fileChooser", "id": "left-pick", "multiple": false, "accept": ""}),
    );
    runtime.click("browser-files:choose");
    main_mut(&mut runtime).focus_pane(right);
    settle(&mut runtime);
    runtime
        .resolve_file_dialog_files(Some(vec!["/home/keeper/note.txt".into()]))
        .expect("a dialog");
    settle(&mut runtime);
    let uploads: Vec<&Job> = actions(&runtime)
        .iter()
        .filter_map(|action| match action {
            Action::BrowserFile { job, .. } => Some(job),
            _ => None,
        })
        .collect();
    let [Job::Upload { path, .. }] = uploads[..] else {
        panic!("{uploads:?}");
    };
    assert!(
        path.contains("threadId=t1&") && path.ends_with("chooser=left-pick"),
        "{path}"
    );
    assert_eq!(main_of(&runtime).pane(), right);
    assert_ne!(left, right);
}

#[test]
fn each_panes_sign_in_is_answered_on_its_own_socket() {
    let mut runtime = scene("beside-streaming");
    let [left, right] = with_pages(&mut runtime);
    for ((_, socket), challenge) in [(left, "west"), (right, "east")] {
        says(
            &mut runtime,
            socket,
            json!({"type": "control", "controller": "you", "canOperate": true, "dialog": {
                "type": "auth", "message": "Who", "authChallengeId": challenge,
            }}),
        );
    }
    for ((pane, socket), challenge) in [(left, "west"), (right, "east")] {
        main_mut(&mut runtime).focus_pane(pane);
        settle(&mut runtime);
        runtime.click(&format!("browser-password:{challenge}"));
        runtime.key(KeyEvent::from(Key::Text(challenge.to_owned())));
        // Both pages ask at once.
        let accept = crate::split::inside(&runtime, pane, "browser-sign-in:accept");
        runtime.click(&accept);
        settle(&mut runtime);
        let told = actions(&runtime)
            .iter()
            .rev()
            .find_map(|action| match action {
                Action::Tell { number, message } if message.contains("authChallengeId") => {
                    Some((*number, message.to_string()))
                }
                _ => None,
            });
        let (number, message) = told.expect("an answer");
        assert_eq!(number, socket);
        let message: serde_json::Value = serde_json::from_str(&message).expect("json");
        assert_eq!(message["authChallengeId"], challenge);
        assert_eq!(message["password"], challenge);
    }
}
