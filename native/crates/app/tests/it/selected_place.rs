//! A shelf, a group and a project's folder stay as the user left them when a thread in them is
//! opened, and closed each shows that thread's row alone. Row 1 of the behaviours that are checked
//! on every version, as a table: every place a thread can lie in, as the place was before, by every
//! way a thread is opened that is not a press on its own row (a closed place shows none to press,
//! and no key stops at it).

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use rune::{Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::App;
use talia_native::app::alerts::{Told, clicked};
use talia_native::app::tidy;
use talia_native::{SIZE, scenes};
use talia_native_client::Store;
use talia_native_client::shell::{Section, ThreadRow};

use crate::keyboard::step;
use crate::one_list::{pair_both, serve, serve_signed_in, started};
use crate::palette::chord;
use crate::server::until;
use crate::tidy::{full_list, kept_in};
use crate::window::main_of;
use crate::{enter_text, scene, scene_folder, scene_with, settle};
use talia_native_testing::{Home, call};

/// A place in the list that closes, with a thread in it.
struct Place {
    name: &'static str,
    make: fn(&Path) -> Runtime<App>,
    thread: &'static str,
    /// The other thread, which lies in none.
    other: &'static str,
    /// What its heading begins with, and that of the place it lies in itself.
    headings: &'static [&'static str],
    /// How it was left is kept over a start.
    kept: bool,
}

pub(crate) fn change(
    runtime: &mut Runtime<App>,
    thread: &'static str,
    to: impl Fn(ThreadRow) -> ThreadRow,
) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut shell = (*main.view.shell).clone();
    for row in shell.threads.iter_mut().filter(|row| row.id == thread) {
        *row = Arc::new(to((**row).clone()));
    }
    // As a server's list comes: one section after the other.
    shell.threads.sort_by_key(|row| row.section);
    main.view.shell = Arc::new(shell);
    settle(runtime);
}

pub(crate) fn snoozed(row: ThreadRow) -> ThreadRow {
    row.snoozed(scenes::NOW + 3 * 3_600_000)
}

fn tools(folder: &Path) -> Runtime<App> {
    let mut runtime = scene_with(folder.to_owned(), "tools", SIZE, || scenes::NOW);
    kept_in(&mut runtime, folder);
    change(&mut runtime, "t1", |row| row);
    runtime
}

fn groups(folder: &Path) -> Runtime<App> {
    scene_with(folder.to_owned(), "thread-groups", SIZE, || scenes::NOW)
}

const PLACES: &[Place] = &[
    Place {
        name: "Working",
        make: tools,
        thread: "t2",
        other: "t1",
        headings: &["Working"],
        kept: true,
    },
    Place {
        name: "Snoozed",
        make: |folder| {
            let mut runtime = tools(folder);
            change(&mut runtime, "t5", snoozed);
            runtime
        },
        thread: "t5",
        other: "t1",
        headings: &["Snoozed"],
        kept: true,
    },
    Place {
        name: "Settled",
        make: tools,
        thread: "t6",
        other: "t1",
        headings: &["Settled"],
        kept: true,
    },
    Place {
        name: "a group",
        make: groups,
        thread: "t3",
        other: "t1",
        headings: &["Lamps"],
        kept: true,
    },
    Place {
        name: "a group with a pinned one",
        make: |folder| {
            let mut runtime = groups(folder);
            change(&mut runtime, "t2", |mut row| {
                row.pinned = true;
                row
            });
            runtime
        },
        thread: "t3",
        other: "t1",
        headings: &["Lamps"],
        kept: true,
    },
    Place {
        name: "a group in Settled",
        make: |folder| {
            let mut runtime = groups(folder);
            change(&mut runtime, "t5", ThreadRow::settled);
            press(&mut runtime, "Settled");
            runtime
        },
        thread: "t5",
        other: "t1",
        headings: &["Harbour"],
        kept: false,
    },
    Place {
        name: "a project's folder",
        make: crate::folders::folders,
        thread: "h1",
        other: "t2",
        headings: &["Harbour"],
        kept: true,
    },
];

/// A way to open a thread: what comes before the place is closed, and the way itself.
type Way = (
    &'static str,
    fn(&mut Runtime<App>, &Place),
    fn(&mut Runtime<App>, &Place),
);

pub(crate) fn go(runtime: &mut Runtime<App>, thread: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread(thread);
    settle(runtime);
}

fn title(runtime: &Runtime<App>, thread: &str) -> String {
    let row = main_of(runtime).view.shell.thread(thread);
    row.expect("a thread").title.clone()
}

const WAYS: &[Way] = &[
    (
        "search",
        |_, _| (),
        |runtime, place| {
            let words = title(runtime, place.thread);
            runtime.click("search");
            settle(runtime);
            enter_text(runtime, &words);
            runtime.click(&format!("found:{}", place.thread));
            settle(runtime);
            let main = runtime.state.main_mut().expect("the main screen");
            main.end_search();
        },
    ),
    (
        "palette",
        |_, _| (),
        |runtime, place| {
            let words = title(runtime, place.thread);
            chord(runtime);
            enter_text(runtime, &words);
            runtime.key(KeyEvent::from(Key::Enter));
        },
    ),
    (
        "link",
        |_, _| (),
        |runtime, place| {
            let main = runtime.state.main_mut().expect("the main screen");
            main.follow_link(&format!("t3-thread://v1/{}", place.thread), false);
        },
    ),
    (
        "notification",
        |_, _| (),
        |runtime, place| {
            let told = Told {
                server: String::new(),
                thread: place.thread.to_owned(),
            };
            runtime.update(move |app, tx| clicked(app, &told, tx));
        },
    ),
    (
        "tab",
        |runtime, place| {
            let main = runtime.state.main_mut().expect("the main screen");
            main.open_row(place.thread);
            main.open_to_side(place.other);
            settle(runtime);
        },
        |runtime, place| {
            let main = runtime.state.main_mut().expect("the main screen");
            let title = &main.view.shell.thread(place.thread).expect("it").title;
            let layout = main.layout().expect("tabs");
            let named = |tab: &&_| main.tab_name(tab).title == *title;
            let tab = layout.tabs().find(named).map(|tab| tab.id.clone());
            let tab = tab.expect("its tab");
            main.show_tab(&tab);
        },
    ),
    (
        "back",
        |runtime, place| {
            go(runtime, place.thread);
            go(runtime, place.other);
        },
        |runtime, _| runtime.click("back"),
    ),
    (
        "related",
        |_, _| (),
        |runtime, place| {
            let main = runtime.state.main_mut().expect("the main screen");
            main.open_related(place.thread);
        },
    ),
];

/// The headings that begin so: the way to each, and whether it is open.
pub(crate) fn heading(runtime: &Runtime<App>, begins: &str) -> Option<(String, bool)> {
    let elements = runtime.elements().into_iter();
    let mut found = elements.filter_map(|one| {
        let named = one.accessible_name.as_deref()?.starts_with(begins);
        let open = one.expanded?;
        (named && one.role == "button").then(|| (one.path.to_string(), open))
    });
    found.next()
}

fn press(runtime: &mut Runtime<App>, begins: &str) {
    let (path, _) = heading(runtime, begins).expect("a heading");
    runtime.click(&path);
    settle(runtime);
}

fn is_open(runtime: &Runtime<App>, place: &Place) -> bool {
    let mut headings = place.headings.iter();
    headings.all(|begins| heading(runtime, begins).is_some_and(|(_, open)| open))
}

fn drawn(runtime: &Runtime<App>, thread: &str) -> bool {
    let card = format!("{thread}/card");
    let all = runtime.elements();
    all.iter().any(|one| one.path.ends_with(&card))
}

/// Presses the headings, the inner first, until each is as wanted.
fn turn(runtime: &mut Runtime<App>, place: &Place, open: bool) {
    for begins in place.headings.iter().rev() {
        // One in a closed place has none to press.
        if let Some((path, is)) = heading(runtime, begins)
            && is != open
        {
            runtime.click(&path);
            settle(runtime);
        }
    }
}

/// Closes the place as a person does, whatever it was.
fn close(runtime: &mut Runtime<App>, place: &Place) {
    for begins in place.headings {
        if let Some((path, false)) = heading(runtime, begins) {
            runtime.click(&path);
            settle(runtime);
        }
    }
    turn(runtime, place, false);
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Before {
    Untouched,
    Closed,
    ClosedBeforeTheStart,
}

#[test]
fn a_thread_that_is_opened_is_seen_in_what_it_lies_in() {
    let mut wrong = Vec::new();
    let mut lines = 0;
    for place in PLACES {
        for before in [
            Before::Untouched,
            Before::Closed,
            Before::ClosedBeforeTheStart,
        ] {
            if before == Before::ClosedBeforeTheStart && !place.kept {
                continue;
            }
            for (way, prepare, open) in WAYS {
                lines += 1;
                let line = format!("{}, {before:?}, by {way}", place.name);
                let folder = scene_folder();
                let mut runtime = (place.make)(&folder);
                if before == Before::ClosedBeforeTheStart {
                    go(&mut runtime, place.other);
                    close(&mut runtime, place);
                    drop(runtime);
                    runtime = (place.make)(&folder);
                }
                go(&mut runtime, place.other);
                prepare(&mut runtime, place);
                assert_eq!(
                    main_of(&runtime).thread_id(),
                    Some(place.other),
                    "{line}: before"
                );
                if before == Before::Closed {
                    close(&mut runtime, place);
                }
                if before != Before::Untouched {
                    assert!(!is_open(&runtime, place), "{line}: it was not closed");
                    assert!(
                        !drawn(&runtime, place.thread),
                        "{line}: a row in a closed one"
                    );
                }

                let left = is_open(&runtime, place);
                open(&mut runtime, place);
                settle(&mut runtime);
                assert_eq!(
                    main_of(&runtime).thread_id(),
                    Some(place.thread),
                    "{line}: the way led elsewhere"
                );
                if is_open(&runtime, place) != left || !drawn(&runtime, place.thread) {
                    wrong.push(line);
                    continue;
                }

                // Closed over it: it stays closed, and the thread's own row stays to be seen.
                turn(&mut runtime, place, false);
                settle(&mut runtime);
                if is_open(&runtime, place) || !drawn(&runtime, place.thread) {
                    wrong.push(format!("{line}, then closed over it"));
                }
                // Opened another time, it is as it was left.
                go(&mut runtime, place.other);
                go(&mut runtime, place.thread);
                if is_open(&runtime, place) || !drawn(&runtime, place.thread) {
                    wrong.push(format!("{line}, then opened again"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert_eq!(lines, WAYS.len() * (PLACES.len() * 2 + 6));
}

/// Closes a shelf with a press of its own, also one that was never opened.
fn close_shelf(runtime: &mut Runtime<App>, shelf: &str) {
    let (path, open) = heading(runtime, shelf).expect("a shelf");
    for _ in 0..if open { 1 } else { 2 } {
        runtime.click(&path);
        settle(runtime);
    }
    assert_eq!(heading(runtime, shelf).map(|it| it.1), Some(false));
}

fn in_section(section: Section) -> impl Fn(ThreadRow) -> ThreadRow {
    move |mut row| {
        if section == Section::Snoozed {
            return snoozed(row);
        }
        (row.section, row.settled) = (section, section == Section::Settled);
        row
    }
}

/// Three threads in every shelf, and one that is active.
fn full_shelves() -> Runtime<App> {
    shelved(scene("several"))
}

fn shelved(mut runtime: Runtime<App>) -> Runtime<App> {
    full_list(&mut runtime, &[]);
    go(&mut runtime, "t30");
    // No others, so that every heading is in sight.
    let main = runtime.state.main_mut().expect("the main screen");
    let mut shell = (*main.view.shell).clone();
    let listed = |id: &str| SHELVES.iter().any(|(_, threads)| threads.contains(&id));
    shell
        .threads
        .retain(|row| row.id == "t30" || listed(&row.id));
    main.view.shell = Arc::new(shell);
    for (section, threads) in SHELVES {
        for thread in *threads {
            change(&mut runtime, thread, in_section(*section));
        }
    }
    runtime
}

const SHELVES: &[(Section, [&str; 3])] = &[
    (Section::Working, ["t12", "t11", "t10"]),
    (Section::Snoozed, ["t9", "t8", "t7"]),
    (Section::Settled, ["t6", "t5", "t4"]),
];

/// The threads of the shelves that have a row.
fn on_shelves(runtime: &Runtime<App>) -> Vec<&'static str> {
    let all = SHELVES.iter().flat_map(|(_, threads)| *threads);
    all.filter(|thread| drawn(runtime, thread)).collect()
}

#[test]
fn a_closed_shelf_shows_the_open_thread_alone() {
    let mut runtime = full_shelves();
    let open = |runtime: &Runtime<App>, shelf: &str| heading(runtime, shelf).map(|it| it.1);
    for (section, [first, second, third]) in SHELVES {
        let shelf = format!("{section:?}");
        for thread in [second, first, third] {
            go(&mut runtime, thread);
            assert_eq!(on_shelves(&runtime), [*thread], "{shelf}");
            assert_eq!(open(&runtime, &shelf), Some(false), "{shelf}");
        }
        // Its heading opens the rest, and closes it to the one row again.
        press(&mut runtime, &shelf);
        assert_eq!(on_shelves(&runtime), [*first, *second, *third], "{shelf}");
        press(&mut runtime, &shelf);
        assert_eq!(on_shelves(&runtime), [*third], "{shelf}");
        // One the user opened stays open when the thread is left.
        press(&mut runtime, &shelf);
        go(&mut runtime, "t30");
        assert_eq!(on_shelves(&runtime), [*first, *second, *third], "{shelf}");
        press(&mut runtime, &shelf);
        assert!(on_shelves(&runtime).is_empty(), "{shelf}");
    }
}

#[test]
fn a_shelf_stays_as_it_was_left_while_the_open_thread_comes_and_goes() {
    let mut runtime = tools(&scene_folder());
    let open = |runtime: &Runtime<App>| heading(runtime, "Working").map(|it| it.1);
    go(&mut runtime, "t4");
    for left in [false, true] {
        // Three messages, one after the other: it works, and is done.
        for message in 1..=3 {
            change(&mut runtime, "t4", in_section(Section::Working));
            assert_eq!(open(&runtime), Some(left), "message {message}");
            assert!(drawn(&runtime, "t4"), "message {message}");
            change(&mut runtime, "t4", in_section(Section::Active));
            assert_eq!(open(&runtime), Some(left), "message {message}, done");
            assert!(drawn(&runtime, "t4"), "message {message}, done");
        }
        press(&mut runtime, "Working");
    }
}

/// A closed place opens neither by a press on the row that is left of it nor when its open thread
/// is asked for from somewhere else.
#[test]
fn asked_for_again_the_open_threads_place_stays_closed() {
    for place in PLACES {
        for (way, _, ask) in WAYS {
            if ["back", "tab"].contains(way) {
                continue;
            }
            let line = format!("{}, by {way}", place.name);
            let mut runtime = (place.make)(&scene_folder());
            go(&mut runtime, place.thread);
            turn(&mut runtime, place, false);
            let card = format!("{}/card", place.thread);
            let all = runtime.elements();
            let row = { all.iter() }
                .find(|one| one.path.ends_with(&card))
                .map(|one| one.path.to_string());
            runtime.click(&row.unwrap_or_else(|| panic!("{line}: no row")));
            settle(&mut runtime);
            assert_eq!(main_of(&runtime).thread_id(), Some(place.thread), "{line}");
            assert!(!is_open(&runtime, place), "{line}: by its own row");
            ask(&mut runtime, place);
            settle(&mut runtime);
            assert!(!is_open(&runtime, place), "{line}");
            assert!(drawn(&runtime, place.thread), "{line}");
        }
    }
}

#[test]
fn an_open_thread_that_moves_to_a_closed_shelf_is_seen_there() {
    type Move = (&'static str, fn(ThreadRow) -> ThreadRow, &'static str);
    let moves: &[Move] = &[
        (
            "starts to work",
            |mut row| {
                row.section = Section::Working;
                row
            },
            "Working",
        ),
        ("is snoozed", snoozed, "Snoozed"),
        ("is settled", ThreadRow::settled, "Settled"),
    ];
    for closed in [false, true] {
        for (moved, to, begins) in moves {
            let line = format!("{moved}, closed before: {closed}");
            let mut runtime = tools(&scene_folder());
            go(&mut runtime, "t1");
            // One of each is there, so that each shelf can be closed.
            change(&mut runtime, "t5", snoozed);
            if closed {
                for shelf in ["Working", "Snoozed", "Settled"] {
                    close_shelf(&mut runtime, shelf);
                }
            }
            go(&mut runtime, "t4");
            change(&mut runtime, "t4", to);
            let open = heading(&runtime, begins).map(|it| it.1);
            assert_eq!(open, Some(false), "{line}");
            assert!(drawn(&runtime, "t4"), "{line}");

            // What wakes or is taken up again is in the list, which is never closed.
            change(&mut runtime, "t4", |mut row| {
                (row.section, row.snooze, row.settled) = (Section::Active, None, false);
                row
            });
            assert!(drawn(&runtime, "t4"), "{line}, and back");
            let open = heading(&runtime, begins).map(|it| it.1);
            assert_eq!(open, Some(false), "{line}: as it was left");
        }
    }
}

#[test]
fn the_keys_stop_at_the_open_threads_row_in_a_closed_place() {
    for place in PLACES {
        let mut runtime = (place.make)(&scene_folder());
        go(&mut runtime, place.other);
        close(&mut runtime, place);
        // A closed one has nothing to stop at: going round never leads into it.
        for _ in 0..12 {
            step(&mut runtime, false);
            assert_ne!(main_of(&runtime).thread_id(), Some(place.thread));
            let open = main_of(&runtime).thread_id().expect("a thread").to_owned();
            assert!(drawn(&runtime, &open), "{}: {open} is not seen", place.name);
        }
        // From the row that is left of it the keys go on to its neighbours.
        for back in [false, true] {
            go(&mut runtime, place.thread);
            turn(&mut runtime, place, false);
            let order = tidy::drawn(&runtime.state).into_iter();
            let order: Vec<String> = order.map(|one| one.thread).collect();
            let at = { order.iter() }.position(|one| one == place.thread);
            let at = at.unwrap_or_else(|| panic!("{}: not in {order:?}", place.name));
            let next = if back {
                at.checked_sub(1)
            } else {
                Some(at + 1)
            };
            step(&mut runtime, back);
            let open = main_of(&runtime).thread_id().expect("a thread").to_owned();
            assert!(drawn(&runtime, &open), "{}: {open} is not seen", place.name);
            if let Some(next) = next.and_then(|next| order.get(next)) {
                assert_eq!(open, *next, "{}, back: {back}, of {order:?}", place.name);
            }
        }
    }
}

/// With two servers a shelf holds the threads of both, and so does the start of the app.
#[test]
fn with_two_servers_and_after_a_start_a_closed_shelf_shows_the_open_thread() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (first, second, own) = (Home::new(), Home::new(), Home::new());
    let (a, session, link_a) = serve_signed_in(&tokio, &first, "one", "First thread");
    let (b, link_b) = serve(&tokio, &second, "two", "Second thread");
    let store = Store::in_home(&own.path().join("home"));
    let (id_a, _) = pair_both(&store, &link_a, &link_b);
    let command = json!({"type": "thread.settle", "commandId": "c-settle", "threadId": "one"});
    tokio.block_on(call(&session, "orchestration.dispatchCommand", &command));

    let mut runtime = started(&store);
    let settled = |runtime: &Runtime<App>| heading(runtime, "Settled").map(|it| it.1);
    until(
        &mut runtime,
        "the settled one of the other server",
        |runtime| main_of_is(runtime, "two") && settled(runtime) == Some(false),
    );
    // Closed by hand, on the screen of the server that is shown.
    for _ in 0..2 {
        let (path, _) = heading(&runtime, "Settled").expect("the shelf");
        runtime.click(&path);
        settle(&mut runtime);
    }
    assert_eq!(settled(&runtime), Some(false));
    let told = Told {
        server: id_a,
        thread: "one".to_owned(),
    };
    runtime.update(move |app, tx| clicked(app, &told, tx));
    until(&mut runtime, "its row", |runtime| {
        main_of_is(runtime, "one") && settled(runtime) == Some(false) && drawn(runtime, "one")
    });
    // The next start opens the thread, and leaves its shelf closed.
    drop(runtime);
    let mut runtime = started(&store);
    until(&mut runtime, "its row after a start", |runtime| {
        main_of_is(runtime, "one") && settled(runtime) == Some(false) && drawn(runtime, "one")
    });
    drop(runtime);
    tokio.block_on(a.kill());
    tokio.block_on(b.kill());
}

fn main_of_is(runtime: &Runtime<App>, thread: &str) -> bool {
    { runtime.state.main() }.is_some_and(|main| main.thread_id() == Some(thread))
}

/// A message is sent and its thread leaves for Working: the headings come up by a row, and a press
/// that was on its way to the next thread lands on one of them.
#[test]
fn a_press_on_a_heading_that_a_sent_message_moved_opens_no_shelf() {
    static AFTER: AtomicI64 = AtomicI64::new(0);
    let clock = || scenes::NOW + AFTER.load(Ordering::SeqCst);
    let mut runtime = shelved(crate::scene_timed("several", clock));
    for (section, _) in SHELVES {
        close_shelf(&mut runtime, &format!("{section:?}"));
    }
    runtime.state.shift_guard = true;
    let working = |runtime: &Runtime<App>| heading(runtime, "Working").map(|it| it.1);
    let press = |runtime: &mut Runtime<App>| {
        let (path, _) = heading(runtime, "Working").expect("the heading");
        runtime.click(&path);
        settle(runtime);
    };

    // One that stands still takes each press.
    AFTER.fetch_add(5_000, Ordering::SeqCst);
    press(&mut runtime);
    assert_eq!(working(&runtime), Some(true));
    press(&mut runtime);
    assert_eq!(working(&runtime), Some(false));

    runtime.click("message");
    enter_text(&mut runtime, "Go on");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    AFTER.fetch_add(200, Ordering::SeqCst);
    change(&mut runtime, "t30", in_section(Section::Working));
    assert_eq!(working(&runtime), Some(false), "sending opens nothing");
    AFTER.fetch_add(300, Ordering::SeqCst);
    press(&mut runtime);
    assert_eq!(working(&runtime), Some(false), "it had just moved");

    AFTER.fetch_add(1_000, Ordering::SeqCst);
    press(&mut runtime);
    assert_eq!(working(&runtime), Some(true), "it is meant now");
}

/// The same with the first message of a new thread, whose row stands above all others.
#[test]
fn a_press_on_a_heading_that_a_new_thread_moved_opens_no_shelf() {
    static AFTER: AtomicI64 = AtomicI64::new(0);
    let clock = || scenes::NOW + AFTER.load(Ordering::SeqCst);
    let mut runtime = crate::scene_timed("drafts", clock);
    close_shelf(&mut runtime, "Working");
    runtime.state.shift_guard = true;
    let working = |runtime: &Runtime<App>| heading(runtime, "Working").map(|it| it.1);
    let drafts = |runtime: &Runtime<App>| main_of(runtime).listed_drafts().len();
    crate::keyboard::letter(&mut runtime, '1');
    settle(&mut runtime);
    AFTER.fetch_add(5_000, Ordering::SeqCst);
    let before = drafts(&runtime);
    // It is sent, and the server lists it among those that work.
    let main = runtime.state.main_mut().expect("the main screen");
    let id = main.thread_id().expect("the draft").to_owned();
    let mut view = main.view.clone();
    let shell = Arc::make_mut(&mut view.shell);
    let mut row = (*shell.threads[0]).clone();
    row.id = id;
    let row = in_section(Section::Working)(row);
    shell.threads.push(Arc::new(row));
    main.show_at_once(view);
    settle(&mut runtime);
    assert_eq!(drafts(&runtime), before - 1, "it is no draft any more");

    let press = |runtime: &mut Runtime<App>| {
        let (path, _) = heading(runtime, "Working").expect("the heading");
        runtime.click(&path);
        settle(runtime);
    };
    press(&mut runtime);
    assert_eq!(working(&runtime), Some(false), "it had just moved");
    AFTER.fetch_add(1_000, Ordering::SeqCst);
    press(&mut runtime);
    assert_eq!(working(&runtime), Some(true), "it is meant now");
}
