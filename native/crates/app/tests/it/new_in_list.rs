//! The first message of a new thread is sent: the thread is in the list from that key on, once and
//! in one place, until the server's own row stands there. One that is not started leaves it again.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native_client::connection::State as Connection;
use talia_native_client::{Event, NOT_REACHED, Refusal};

use crate::send_flow::{
    LAUNCH, LISTED, MADE, Start, WORDS, answer, asked, hear, list_has_it, refuse, time_goes_on,
};
use crate::window::main_of;
use crate::{FRAME, settle};

const STANDS: f32 = 0.75;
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
    let case = format!("{choices:?}");
    is_there_once(chosen(start, choices), start, &case, Told::default());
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

/// How the server tells of the thread.
#[derive(Clone, Copy, Default)]
struct Told {
    /// The connection is away in these frames, and what says so may move the list.
    away: Option<(usize, usize)>,
    /// The list has it before the launch is answered.
    list_first: bool,
}

/// Once in each frame, and where it came to from the time on that it is to be seen.
fn is_there_once(mut runtime: Runtime<App>, start: &Start, case: &str, told: Told) {
    let Told { away, list_first } = told;
    let answers = |runtime: &mut Runtime<App>| {
        answer(runtime, LAUNCH, json!({"sequence": MADE}));
    };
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
        }
        match (at, list_first) {
            (30, false) | (45, true) => answers(&mut runtime),
            (30, true) | (45, false) => {
                list_has_it(&mut runtime, None);
                assert!(main_of(&runtime).view.shell.thread(&id).is_some());
            }
            _ => {}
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
    is_there_once(runtime, &start, "open", Told::default());
}

#[test]
fn a_new_thread_stays_in_the_list_while_the_connection_is_away() {
    let start = Start::default();
    let told = Told {
        away: Some((8, 24)),
        ..Told::default()
    };
    is_there_once(start.written(), &start, "away", told);
}

/// The two come on different ways, and either can be first.
#[test]
fn a_new_thread_stays_in_the_list_that_has_it_before_the_answer() {
    let start = Start::default();
    let told = Told {
        list_first: true,
        ..Told::default()
    };
    is_there_once(start.written(), &start, "the list first", told);
}

/// The folders' names, from the top.
fn folders(runtime: &Runtime<App>) -> Vec<String> {
    let all = runtime.elements().into_iter();
    let mut all: Vec<_> = all
        .filter(|one| !one.exiting && one.key.as_deref() == Some("folder"))
        .map(|one| {
            (
                one.rect[1],
                one.accessible_name.unwrap_or_default().to_string(),
            )
        })
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.into_iter().map(|(_, name)| name).collect()
}

/// In the list by project the folder goes up with the key too, and not only with the server's row:
/// it stands by its newest thread. So do the keys that go through the list.
#[test]
fn the_folder_of_a_new_thread_goes_up_with_the_key() {
    for order in ["updated_at", "created_at"] {
        let start = Start {
            project: "p2",
            ..Start::default()
        };
        let choices = [
            ("boringSidebarEnabled", json!(true)),
            ("sidebarProjectSortOrder", json!(order)),
        ];
        let first = |runtime: &Runtime<App>| folders(runtime).swap_remove(0);
        let mut runtime = chosen(&start, &choices);
        assert!(first(&runtime).contains("Lighthouse"), "{order}");
        start.send(&mut runtime);
        for _ in 0..30 {
            frame(&mut runtime);
        }
        assert!(first(&runtime).contains("Harbour map"), "{order}");
        let id = started(&runtime);
        let keys = main_of(&runtime).listed_order();
        assert_eq!(keys.first(), Some(&id), "{order}");
        answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
        list_has_it(&mut runtime, None);
        assert_eq!(main_of(&runtime).listed_order(), keys, "{order}");
        // And its row in each frame.
        comes_once(&start, &choices);
    }
}

/// The middle of this part of the thread's row, while it has it. A row goes by another name each
/// time it went across the others.
fn part(runtime: &Runtime<App>, thread: &str, part: &str) -> Option<[f32; 2]> {
    let all = runtime.elements();
    let is_own = |path: &str| {
        path.split('/')
            .any(|one| one.split('~').next() == Some(thread))
    };
    let mut own = { all.iter() }.filter(|one| !one.exiting && is_own(&one.path));
    let one = own.find(|one| one.path.rsplit('/').next() == Some(part))?;
    let [x, y, w, h] = one.rect;
    Some([x + w / 2.0, y + h / 2.0])
}

/// A press that stays down goes from one place to the other. Whether a row is on the pointer then.
fn lifts(runtime: &mut Runtime<App>, [x, y]: [f32; 2], [to_x, to_y]: [f32; 2]) -> bool {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    frame(runtime);
    for part in [0.5, 1.0] {
        runtime.pointer_move(x + (to_x - x) * part, y + (to_y - y) * part);
        frame(runtime);
    }
    let lifted = runtime.state.is_dragging_row();
    runtime.pointer_up(to_x, to_y);
    settle(runtime);
    lifted
}

/// Nothing can be done yet to a thread that is being started: it has no button that would do
/// nothing, and is not picked up. Both are there with the server's row.
#[test]
fn a_thread_that_is_being_started_is_not_settled_or_picked_up() {
    let lists: [&[(&'static str, Value)]; 3] = [
        &[],
        &[("sidebarThreadList", json!("short"))],
        &[("boringSidebarEnabled", json!(true))],
    ];
    for list in lists {
        let start = Start::default();
        let mut runtime = chosen(&start, list);
        start.send(&mut runtime);
        let id = started(&runtime);
        for there in [false, true] {
            if there {
                answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
                list_has_it(&mut runtime, None);
            }
            // The list takes no press right after it has moved.
            for _ in 0..90 {
                frame(&mut runtime);
            }
            assert_eq!(
                part(&runtime, &id, "row-settle").is_some(),
                there,
                "{list:?}"
            );
            let from = part(&runtime, &id, "card").expect("its place");
            // Where a drop does nothing.
            let to = [from[0] + 30.0, from[1]];
            assert_eq!(lifts(&mut runtime, from, to), there, "{list:?}");
        }
    }
}

/// "Settle" of another row is pulled over it: only that one is marked.
#[test]
fn a_pull_over_the_rows_leaves_out_a_thread_that_is_being_started() {
    let start = Start::default();
    let mut runtime = start.written();
    runtime.click("Working");
    runtime.click("message");
    settle(&mut runtime);
    start.send(&mut runtime);
    let id = started(&runtime);
    for there in [false, true] {
        if there {
            answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
            list_has_it(&mut runtime, None);
        }
        for _ in 0..90 {
            frame(&mut runtime);
        }
        let from = part(&runtime, "t2", "row-settle").expect("its place");
        let to = part(&runtime, &id, "card").expect("its place");
        runtime.pointer_move(from[0], from[1]);
        for _ in 0..60 {
            frame(&mut runtime);
        }
        runtime.pointer_down(from[0], from[1]);
        frame(&mut runtime);
        runtime.pointer_move(to[0], to[1]);
        frame(&mut runtime);
        assert!(
            part(&runtime, "t2", "verb").is_some(),
            "the one that was pressed"
        );
        assert_eq!(part(&runtime, &id, "verb").is_some(), there);
        runtime.key(KeyEvent::from(Key::Escape));
        runtime.pointer_up(to[0], to[1]);
        settle(&mut runtime);
    }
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
