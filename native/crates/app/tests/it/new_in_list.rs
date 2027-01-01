//! The first message of a new thread is sent: the thread is in the list from that key on, once and
//! in one place, until the server's own row stands there. One that is not started leaves it again.

use rune::{ElementInfo, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::connection::State as Connection;
use talia_native_client::{Event, NOT_REACHED, Refusal};

use crate::send_flow::{
    LAUNCH, Start, WORDS, answer, asked, hear, list_has_it, refuse, time_goes_on,
};
use crate::window::main_of;
use crate::{FRAME, settle};

const STANDS: f32 = 0.75;
/// Where the scene's list is in the server's log (`scenes.rs`), and where the launch then stands.
const LISTED: i64 = 40;
const MADE: i64 = LISTED + 1;
/// A row that comes is there by then (`UNSEEN` and the fade after it).
const COMES: usize = 16;

/// The rows of a thread in the list, each from its top and how much of it is to be seen.
fn rows(runtime: &Runtime<App>, thread: &str) -> Vec<(f32, f32)> {
    let lists = ["threads", "shelves", "short-threads", "short-shelves"];
    let is_row = |one: &&ElementInfo| {
        let mut path = one.path.rsplit('/');
        path.next();
        let name = path.next().is_some_and(|name| name == thread);
        path.next();
        !one.exiting && name && path.next().is_some_and(|list| lists.contains(&list))
    };
    let all = runtime.elements();
    { all.iter().filter(is_row) }
        .map(|one| (one.rect[1], one.opacity * one.layer_opacity))
        .collect()
}

/// What the row says of its thread: in words, or in the label of a sign or of the whole row.
fn says(runtime: &Runtime<App>, thread: &str) -> Option<&'static str> {
    let all = runtime.elements();
    let within = format!("/{thread}/");
    let own = { all.iter() }.filter(|one| !one.exiting && one.path.contains(&within));
    let mut said = own
        .flat_map(|one| [one.text.as_deref(), one.label.as_deref()])
        .flatten()
        .map(str::to_lowercase);
    // A screen reader hears "connecting" of what is set up (`Mark::spoken`).
    let states = [
        ("reconnecting", "Reconnecting"),
        ("setting up", "Setting up"),
        ("connecting", "Setting up"),
        ("working", "Working"),
    ];
    said.find_map(|said| {
        let state = states.iter().find(|(words, _)| said.contains(words));
        state.map(|(_, state)| *state)
    })
}

fn frame(runtime: &mut Runtime<App>) {
    time_goes_on(runtime);
    runtime.frame(FRAME);
}

/// The thread whose start was asked for last.
fn started(runtime: &Runtime<App>) -> String {
    let (_, launch) = asked(runtime, LAUNCH).expect("a launch");
    let id = launch.payload["threadId"].as_str();
    id.expect("its id").to_owned()
}

fn chosen(start: &Start, choices: &[(&'static str, Value)]) -> Runtime<App> {
    let mut runtime = start.written();
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        for (key, value) in choices {
            main.keep_preference(key, value.clone());
        }
    });
    settle(&mut runtime);
    runtime
}

fn comes_once(start: &Start, choices: &[(&'static str, Value)]) {
    is_there_once(chosen(start, choices), start, &format!("{choices:?}"), None);
}

fn connected(runtime: &mut Runtime<App>, is: bool) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        let mut view = main.view.clone();
        view.connection = if is {
            Connection::Connected { failures: 0 }
        } else {
            Connection::Waiting {
                failures: 1,
                reason: "The server did not answer".into(),
            }
        };
        main.show_at_once(view);
    });
}

/// Once in each frame, and where it came to from the time on that it is to be seen. The connection
/// is `away` in these frames, and what says so may move the list.
fn is_there_once(
    mut runtime: Runtime<App>,
    start: &Start,
    case: &str,
    away: Option<(usize, usize)>,
) {
    start.send(&mut runtime);
    let id = started(&runtime);
    let mut place = None;
    for at in 0..90 {
        if at > 0 {
            frame(&mut runtime);
        }
        if let Some((goes, comes)) = away
            && (at == goes || at == comes)
        {
            connected(&mut runtime, at == comes);
        }
        // The server needs as long as on a slow line.
        if at == 30 {
            assert_eq!(says(&runtime, &id), Some("Setting up"), "{case}");
            answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
        }
        if at == 45 {
            list_has_it(&mut runtime, None);
            assert!(main_of(&runtime).view.shell.thread(&id).is_some());
        }
        let there = rows(&runtime, &id);
        let [(top, seen)] = there.as_slice() else {
            panic!("{case}, frame {at}: {} rows", there.len());
        };
        if at < COMES {
            continue;
        }
        assert!(*seen > 0.99, "{case}, frame {at}: seen {seen}");
        let place = *place.get_or_insert(*top);
        let stands = (top - place).abs() < STANDS;
        assert!(
            stands || away.is_some(),
            "{case}, frame {at}: {top}, {place}"
        );
    }
}

#[test]
fn a_new_thread_is_in_the_list_from_the_key_on() {
    comes_once(&Start::default(), &[]);
}

#[test]
fn a_new_thread_with_a_worktree_is_in_the_list_from_the_key_on() {
    let start = Start {
        worktree: true,
        ..Start::default()
    };
    comes_once(&start, &[]);
}

#[test]
fn a_new_thread_is_in_every_kind_of_list() {
    let lists: [&[(&'static str, Value)]; 3] = [
        &[("sidebarThreadList", json!("short"))],
        &[("sidebarWorkingShelfEnabled", json!(false))],
        &[("boringSidebarEnabled", json!(true))],
    ];
    for list in lists {
        comes_once(&Start::default(), list);
    }
}

/// A closed "Working" shows the open thread alone, which the others have; here it is open.
#[test]
fn a_new_thread_is_in_the_open_section_of_what_works() {
    let start = Start::default();
    let mut runtime = start.written();
    runtime.click("Working");
    // Return is the field's again.
    runtime.click("message");
    settle(&mut runtime);
    is_there_once(runtime, &start, "open", None);
}

#[test]
fn a_new_thread_stays_in_the_list_while_the_connection_is_away() {
    let start = Start::default();
    is_there_once(start.written(), &start, "away", Some((8, 24)));
}

/// The keys that go through the list count it too.
#[test]
fn the_keys_reach_a_thread_that_is_being_started() {
    let start = Start::default();
    let mut runtime = start.written();
    start.send(&mut runtime);
    let id = started(&runtime);
    let there = |runtime: &Runtime<App>| {
        let order = main_of(runtime).listed_order();
        order.iter().filter(|one| **one == id).count()
    };
    assert_eq!(there(&runtime), 1);
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    list_has_it(&mut runtime, None);
    assert_eq!(there(&runtime), 1);
}

/// A list that is narrowed to another project does not have it, before the server has it as after.
#[test]
fn a_narrowed_list_has_only_its_own() {
    let start = Start::default();
    let mut runtime = start.written();
    start.send(&mut runtime);
    let id = started(&runtime);
    settle(&mut runtime);
    for (project, count) in [("p2", 0), ("p1", 1)] {
        runtime.update(|app, _| {
            let now = app.time();
            let main = app.main_mut().expect("paired");
            main.set_scope(vec![project.to_owned()], now);
        });
        for _ in 0..30 {
            frame(&mut runtime);
        }
        assert_eq!(rows(&runtime, &id).len(), count, "{project}");
    }
}

/// It leaves the list as a row that is put away does: the others close up and do not turn back.
fn leaves(no: impl FnOnce(&mut Runtime<App>)) {
    let start = Start::default();
    let mut runtime = start.written();
    start.send(&mut runtime);
    let id = started(&runtime);
    for _ in 0..30 {
        frame(&mut runtime);
    }
    assert_eq!(rows(&runtime, &id).len(), 1);
    no(&mut runtime);
    for at in 0..30 {
        frame(&mut runtime);
        assert_eq!(rows(&runtime, &id).len(), 0, "frame {at}");
    }
    let main = main_of(&runtime);
    assert_eq!(main.draft_words(), WORDS);
    assert!(main.draft_page().is_some());
}

#[test]
fn a_thread_that_is_refused_leaves_the_list() {
    leaves(refuse);
}

/// The list has gone past the start and does not have the thread: it was deleted or archived
/// meanwhile, and no row of the server's comes for it.
#[test]
fn a_thread_that_is_gone_again_leaves_the_list() {
    let start = Start::default();
    let mut runtime = start.written();
    start.send(&mut runtime);
    let id = started(&runtime);
    for _ in 0..30 {
        frame(&mut runtime);
    }
    assert_eq!(rows(&runtime, &id).len(), 1);
    assert_eq!(main_of(&runtime).view.shell.sequence, Some(LISTED));
    answer(&mut runtime, LAUNCH, json!({"sequence": LISTED}));
    frame(&mut runtime);
    assert_eq!(rows(&runtime, &id).len(), 0);
}

#[test]
fn a_thread_whose_start_is_not_answered_leaves_the_list() {
    leaves(|runtime| {
        let (number, _) = asked(runtime, LAUNCH).expect("a launch");
        let answer = Err(Refusal {
            tag: NOT_REACHED.to_owned(),
            text: "No answer.".into(),
        });
        hear(runtime, Event::Answered { number, answer });
    });
}

/// Nothing of it can be done yet, and a menu does not open later by itself.
#[test]
fn a_thread_that_is_being_started_has_no_menu() {
    let start = Start::default();
    let mut runtime = start.written();
    start.send(&mut runtime);
    let id = started(&runtime);
    settle(&mut runtime);
    runtime.update(|app, _| {
        let now = app.time();
        let main = app.main_mut().expect("paired");
        main.open_row_menu(&id, rune::PointerPress { x: 90.0, y: 700.0 }, now);
    });
    settle(&mut runtime);
    answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
    list_has_it(&mut runtime, None);
    settle(&mut runtime);
    assert!(main_of(&runtime).row_menu().is_none());
}
