//! A list of threads that is longer than the window, in every frame of a change: a row that was in
//! sight stays there or goes its way, and nowhere is there a hole where rows should be.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};
use talia_native::app::{self, App, Main};
use talia_native_client::shell::{Section, ShellView};

use crate::list_motion::{PITCH, pin, put, told};
use crate::selected_place::go;
use crate::send_flow::{LAUNCH, MADE, Start, answer, list_has_it, refuse, time_goes_on};
use crate::tidy::{full_list, in_sight, list_rect};
use crate::{FRAME, goes_on, scene, scene_in, settle};

/// What the second server of the scene is.
const ELSEWHERE: &str = "env-build";

type Choices = &'static [(&'static str, fn() -> Value)];
/// Every kind of list: the cards, without a section for what works, by project, and the short one.
const KINDS: [Choices; 4] = [
    &[],
    &[("sidebarWorkingShelfEnabled", || json!(false))],
    &[("boringSidebarEnabled", || json!(true))],
    &[("sidebarThreadList", || json!("short"))],
];

/// There a folder shows its newest six.
fn is_by_project(choices: Choices) -> bool {
    { choices.iter() }.any(|one| one.0 == "boringSidebarEnabled")
}

fn choose(main: &mut Main, choices: Choices) {
    for (key, value) in choices {
        main.keep_preference(key, value());
    }
}

/// So low that six threads of a folder are more than it shows.
const LOW: (f32, f32) = (1100.0, 440.0);

/// Thirty threads, of which the newest is open and at the top.
fn long(choices: Choices) -> Runtime<App> {
    let mut runtime = scene_in("several", LOW, goes_on);
    full_list(&mut runtime, &[]);
    runtime.update(|app, _| choose(app.main_mut().expect("paired"), choices));
    runtime.pointer_move(900.0, 200.0);
    go(&mut runtime, "t30");
    runtime
}

/// Where the list is read: at its top, further down, at its end.
const PLACES: [f32; 3] = [0.0, -190.0, -9_000.0];

fn scroll(runtime: &mut Runtime<App>, by: f32) {
    let [x, y, width, height] = list_rect(runtime);
    runtime.wheel(x + width / 2.0, y + height / 2.0, by);
    runtime.pointer_move(900.0, 200.0);
    settle(runtime);
}

/// A row of the list as it is seen now.
#[derive(Clone, Debug)]
struct Row {
    /// Whose it is: a row goes by another name each time it went across the others (`t27~1`).
    name: String,
    top: f32,
    bottom: f32,
    seen: f32,
}

impl Row {
    fn is_thread(&self) -> bool {
        let id = self.name.rsplit(':').next().unwrap_or_default();
        id.strip_prefix('t')
            .is_some_and(|id| id.parse::<u32>().is_ok())
    }
}

/// From the top, without those that leave.
fn rows(runtime: &Runtime<App>) -> Vec<Row> {
    const LISTS: [&str; 5] = [
        "drafts",
        "threads",
        "shelves",
        "short-threads",
        "short-shelves",
    ];
    let mut all: Vec<_> = { runtime.elements().into_iter() }
        .filter(|one| !one.exiting)
        .filter_map(|one| {
            // What is in the row glides; the row itself is at its new place at once.
            let (row, _) = one.path.rsplit_once('/')?;
            let (list, name) = row.rsplit_once('/')?;
            let (_, list) = list.rsplit_once('/')?;
            LISTS.contains(&list).then(|| Row {
                name: name.split('~').next().unwrap_or_default().to_owned(),
                top: one.rect[1],
                bottom: one.rect[1] + one.rect[3],
                seen: one.opacity * one.layer_opacity,
            })
        })
        .collect();
    all.sort_by(|a, b| a.top.total_cmp(&b.top));
    all
}

/// The list frame by frame.
struct Film {
    case: String,
    /// The rows that come, go or fade: they may be away.
    changed: Vec<String>,
    /// How far a row may go from one frame to the next.
    step: f32,
    was: Vec<Row>,
    frame: usize,
}

impl Film {
    fn new(runtime: &Runtime<App>, case: impl Into<String>, changed: &[&str]) -> Self {
        Self {
            case: case.into(),
            changed: changed.iter().map(|one| (*one).to_owned()).collect(),
            step: PITCH / 2.0,
            was: rows(runtime),
            frame: 0,
        }
    }

    fn look(&mut self, runtime: &Runtime<App>) {
        self.frame += 1;
        let (case, frame) = (&self.case, self.frame);
        let [_, top, _, height] = list_rect(runtime);
        let now = rows(runtime);
        let others = |row: &&Row| row.is_thread() && !self.changed.contains(&row.name);
        let whole = |row: &&Row| row.top >= top - 0.5 && row.bottom <= top + height + 0.5;
        for was in self.was.iter().filter(others).filter(whole) {
            let Some(is) = now.iter().find(|row| row.name == was.name) else {
                panic!("{case}, frame {frame}: {} is gone", was.name);
            };
            // One that came into sight just before may still be on its way in.
            let least = was.seen.min(0.99) - 0.01;
            assert!(is.seen >= least, "{case}, frame {frame}: {was:?}, {is:?}");
            let went = (is.top - was.top).abs();
            assert!(went < self.step, "{case}, frame {frame}: {was:?}, {is:?}");
        }
        // One row and the heading above it may be on their way in or out.
        let mut covered = top;
        for row in now.iter().filter(|row| row.seen > 0.05) {
            if row.bottom < top || row.top > top + height {
                continue;
            }
            let hole = row.top - covered;
            assert!(
                hole < 2.0 * PITCH,
                "{case}, frame {frame}: {hole} above {row:?}"
            );
            covered = covered.max(row.bottom);
        }
        let hole = top + height - covered;
        assert!(
            hole < 2.0 * PITCH,
            "{case}, frame {frame}: {hole} at the end"
        );
        self.was = now;
    }

    fn frames(&mut self, runtime: &mut Runtime<App>, count: usize) {
        for _ in 0..count {
            runtime.frame(FRAME);
            self.look(runtime);
            time_goes_on(runtime);
        }
    }
}

fn archived(shell: &mut ShellView, id: &str) {
    shell.threads.retain(|row| row.id != id);
}

/// The open thread goes to "Working" with each message and comes back with the answer, and the list
/// does not follow it: the person looks at the thread.
#[test]
fn a_message_in_a_long_list_moves_no_row_away() {
    for choices in KINDS {
        for by in PLACES {
            let mut runtime = long(choices);
            scroll(&mut runtime, by);
            for section in [Section::Working, Section::Active] {
                let case = format!("{:?} at {by}, {section:?}", choices.first().map(|it| it.0));
                let mut film = Film::new(&runtime, case, &["t30"]);
                told(&mut runtime, |shell| put(shell, "t30", section));
                film.frames(&mut runtime, 30);
            }
        }
    }
}

#[test]
fn a_row_that_leaves_or_comes_in_a_long_list_moves_no_other_away() {
    type Change = (&'static str, fn(&mut ShellView));
    const CHANGES: [Change; 4] = [
        ("settled", |shell| put(shell, "t28", Section::Settled)),
        ("back", |shell| put(shell, "t28", Section::Active)),
        ("pinned", |shell| pin(shell, "t27")),
        ("archived", |shell| archived(shell, "t28")),
    ];
    for choices in KINDS {
        for by in PLACES {
            let mut runtime = long(choices);
            scroll(&mut runtime, by);
            for (name, change) in CHANGES {
                let case = format!("{:?} at {by}, {name}", choices.first().map(|it| it.0));
                // The seventh of a folder is there only while one of the six is away.
                let changed: &[&str] = match is_by_project(choices) {
                    true => &["t24", "t27", "t28"],
                    false => &["t27", "t28"],
                };
                // The heading and the row that come above push the low rows of a folder further than
                // a row slides (`values::list::FAR`). That list is at its top: it is hardly longer than
                // the window.
                if is_by_project(choices) && name == "pinned" {
                    told(&mut runtime, change);
                    settle(&mut runtime);
                    continue;
                }
                let mut film = Film::new(&runtime, case, changed);
                told(&mut runtime, change);
                film.frames(&mut runtime, 30);
            }
        }
    }
}

/// A list that is a few rows longer than the window moves where one of fifty lands at once. The
/// thread at its top edge starts to work, or is settled: the others are seen all the time.
#[test]
fn the_first_thread_in_sight_leaves_alone() {
    for choices in KINDS {
        for by in [-60.0, -130.0, -190.0] {
            for (nth, section) in [
                (0, Section::Working),
                (1, Section::Working),
                (0, Section::Settled),
                (1, Section::Settled),
            ] {
                let mut runtime = long(choices);
                told(&mut runtime, |shell| shell.threads.truncate(12));
                settle(&mut runtime);
                scroll(&mut runtime, by);
                let [_, top, ..] = list_rect(&runtime);
                let all = rows(&runtime);
                let mut threads = { all.iter() }.filter(|row| row.is_thread() && row.bottom > top);
                let name = &threads.nth(nth).expect("a row in sight").name;
                let id = name.rsplit(':').next().expect("its thread").to_owned();
                let case = format!(
                    "{:?} at {by}, {id} {section:?}",
                    choices.first().map(|it| it.0)
                );
                let mut film = Film::new(&runtime, case, &[&id, "t24"]);
                told(&mut runtime, |shell| put(shell, &id, section));
                film.frames(&mut runtime, 30);
            }
        }
    }
}

/// The first message of a new thread: from the key to the server's own row, or to its refusal.
#[test]
fn a_new_thread_in_a_long_list_moves_no_row_away() {
    for choices in KINDS {
        for (by, taken) in [(0.0, true), (-190.0, true), (0.0, false)] {
            let start = Start {
                size: LOW,
                ..Start::default()
            };
            let mut runtime = start.written();
            full_list(&mut runtime, &[]);
            runtime.update(|app, _| choose(app.main_mut().expect("paired"), choices));
            scroll(&mut runtime, by);
            runtime.click("message");
            settle(&mut runtime);
            let case = format!(
                "{:?} at {by}, taken {taken}",
                choices.first().map(|it| it.0)
            );
            // A folder shows the newest six, and the new one is one of them.
            let sixth: &[&str] = if is_by_project(choices) {
                &["t25"]
            } else {
                &[]
            };
            let mut film = Film::new(&runtime, case, sixth);
            start.send(&mut runtime);
            film.look(&runtime);
            time_goes_on(&mut runtime);
            film.frames(&mut runtime, 20);
            if taken {
                answer(&mut runtime, LAUNCH, json!({"sequence": MADE}));
                film.frames(&mut runtime, 5);
                list_has_it(&mut runtime, None);
            } else {
                refuse(&mut runtime);
            }
            film.frames(&mut runtime, 30);
        }
    }
}

/// The same with the threads of two servers in the one list, where the other one tells of its own.
#[test]
fn a_row_of_a_linked_machine_moves_no_other_away() {
    let name = format!("{ELSEWHERE}:t10");
    for by in PLACES {
        let mut runtime = scene("short-list-servers");
        full_list(&mut runtime, &[]);
        scroll(&mut runtime, by);
        for section in [Section::Active, Section::Settled, Section::Working] {
            let mut film = Film::new(&runtime, format!("{section:?} at {by}"), &[&name]);
            runtime.update(|app, tx| {
                let main = app.scripted_aside(ELSEWHERE).expect("the other");
                let mut view = main.view.clone();
                put(Arc::make_mut(&mut view.shell), "t10", section);
                main.show_at_once(view);
                app::poll(app, 0.0, tx);
            });
            film.frames(&mut runtime, 30);
        }
    }
}

/// Nothing glides: it is there in the first frame, and nothing moves after that.
#[test]
fn with_reduced_motion_a_long_list_is_whole_too() {
    for by in PLACES {
        let mut runtime = long(KINDS[0]);
        runtime.set_system_reduced_motion(true);
        scroll(&mut runtime, by);
        for section in [Section::Working, Section::Active, Section::Settled] {
            let mut film = Film::new(&runtime, format!("still at {by}, {section:?}"), &["t30"]);
            film.step = PITCH + 1.0;
            told(&mut runtime, |shell| put(shell, "t30", section));
            film.frames(&mut runtime, 1);
            film.step = 0.75;
            film.frames(&mut runtime, 20);
        }
    }
}

/// A thread is opened that is far away, in the moment in which the rows change: the list is there in
/// the first frame and whole, and only what changed its place glides.
#[test]
fn a_list_that_goes_to_a_row_as_others_change_is_whole() {
    type Change = (&'static str, fn(&mut ShellView));
    const CHANGES: [Change; 3] = [
        ("another leaves", |shell| {
            put(shell, "t28", Section::Settled)
        }),
        ("another works", |shell| put(shell, "t28", Section::Working)),
        ("it goes to the top", |shell| pin(shell, "t3")),
    ];
    for (name, change) in CHANGES {
        let mut runtime = long(KINDS[0]);
        let mut film = Film::new(&runtime, name, &["t3", "t28"]);
        runtime.update(|app, _| {
            app.main_mut().expect("paired").open_thread("t3");
        });
        told(&mut runtime, change);
        // All that was in sight may be far away now, but it goes there once.
        film.was.clear();
        film.frames(&mut runtime, 30);
        settle(&mut runtime);
        in_sight(&runtime, "Tide table 3");
    }
}

/// The open thread is settled and the next one opened, both of them in sight, in a list whose first
/// row is cut at the top: the others close up, and the list goes nowhere.
#[test]
fn a_thread_that_leaves_for_the_next_one_moves_no_other_away() {
    let mut runtime = long(KINDS[0]);
    scroll(&mut runtime, PLACES[1]);
    let [_, top, _, height] = list_rect(&runtime);
    let all = rows(&runtime);
    let threads = || all.iter().filter(|row| row.is_thread());
    assert!(threads().any(|row| row.top < top - 0.5 && row.bottom > top + 0.5));
    let mut whole = threads().filter(|row| row.top >= top && row.bottom <= top + height);
    let mut next = || {
        let row = whole.next().expect("a row in sight");
        let id = row.name.rsplit(':').next();
        id.expect("its thread").to_owned()
    };
    let (leaves, opened) = (next(), next());
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        main.open_thread(&leaves);
    });
    settle(&mut runtime);
    let mut film = Film::new(&runtime, "the next one", &[&leaves]);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("paired");
        main.open_thread(&opened);
    });
    told(&mut runtime, |shell| put(shell, &leaves, Section::Settled));
    film.frames(&mut runtime, 30);
}
