//! The list of threads moves where a server's news change it (`Sidebar.motion.ts`), on Rune's own
//! clock: what is seen at the start, in the middle and at the end.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::{self, App};
use talia_native_client::shell::{Section, ShellView};

use crate::find::searching;
use crate::short_drag::{names, rect, short, short_in, under};
use crate::threads::{choose, right_click};
use crate::tidy::{full_list, list_rect};
use crate::{FRAME, rests, scene, settle};

/// From one card to the next.
pub(crate) const PITCH: f32 = 83.0;

/// A server tells of a change, as the window hears it.
pub(crate) fn told(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ShellView)) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        change(Arc::make_mut(&mut view.shell));
        main.show_at_once(view);
        app::poll(app, 0.0, tx);
    });
}

pub(crate) fn put(shell: &mut ShellView, id: &str, section: Section) {
    let row = { shell.threads.iter_mut() }.find(|row| row.id == id);
    Arc::make_mut(row.expect("the thread")).section = section;
}

/// It goes to the top.
pub(crate) fn pin(shell: &mut ShellView, id: &str) {
    let at = shell.threads.iter().position(|row| row.id == id);
    let mut row = shell.threads.remove(at.expect("the thread"));
    Arc::make_mut(&mut row).pinned = true;
    shell.threads.insert(0, row);
}

/// The cards of this thread: the one that stays, and one that is leaving. One that went across the
/// others goes by another name each time (`t27~1`).
fn cards(runtime: &Runtime<App>, id: &str) -> [Option<ElementInfo>; 2] {
    let all: Vec<_> = { runtime.elements().into_iter() }
        .filter(|one| {
            let of = one.path.strip_suffix("/card").unwrap_or_default();
            let row = of.rsplit('/').next().unwrap_or_default();
            row.split('~').next() == Some(id)
        })
        .collect();
    [false, true].map(|leaving| all.iter().find(|one| one.exiting == leaving).cloned())
}

fn card(runtime: &Runtime<App>, id: &str) -> ElementInfo {
    let [card, _] = cards(runtime, id);
    card.unwrap_or_else(|| panic!("no card of {id}"))
}

fn top(runtime: &Runtime<App>, id: &str) -> f32 {
    card(runtime, id).rect[1]
}

/// Draws until so many milliseconds after the news.
fn frames(runtime: &mut Runtime<App>, count: usize) {
    for _ in 0..count {
        runtime.frame(FRAME);
    }
}

fn between(at: f32, from: f32, to: f32) {
    let (low, high) = (from.min(to), from.max(to));
    assert!(low + 1.0 < at && at < high - 1.0, "{at} of {from} to {to}");
}

fn at(is: f32, should: f32) {
    assert!((is - should).abs() < 0.75, "{is} instead of {should}");
}

/// An agent that works has its server say so again and again. The list stands, and only its row in
/// it is another: put together anew each time, it was a third of what the app at rest cost.
#[test]
fn a_message_of_a_thread_that_stays_does_not_make_the_list_again() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    settle(&mut runtime);
    let made = |runtime: &Runtime<App>| runtime.state.lists_made();
    let before = made(&runtime);
    for step in 0..5 {
        told(&mut runtime, |shell| {
            let row = shell.threads.iter_mut().find(|row| row.id == "t29");
            Arc::make_mut(row.expect("the thread")).title = format!("Step {step}");
        });
        frames(&mut runtime, 2);
    }
    let shown = |text: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.text.as_deref().is_some_and(|own| own.contains(text)))
    };
    assert!(shown("Step 4") && !shown("Step 3"));
    assert_eq!(made(&runtime), before);
    // One that goes elsewhere makes it anew, once.
    told(&mut runtime, |shell| put(shell, "t29", Section::Settled));
    settle(&mut runtime);
    assert_eq!(made(&runtime), before + 1);
}

#[test]
fn a_thread_that_leaves_fades_and_the_next_close_up() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    let first = top(&runtime, "t30");
    told(&mut runtime, |shell| put(shell, "t29", Section::Settled));
    frames(&mut runtime, 2);
    let [stays, leaves] = cards(&runtime, "t29");
    assert!(stays.is_none());
    let leaves = leaves.expect("it is seen leaving");
    assert!(leaves.opacity < 1.0 && leaves.opacity > 0.05, "{leaves:?}");
    between(top(&runtime, "t28"), first + 2.0 * PITCH, first + PITCH);
    // Nothing above it moves.
    at(top(&runtime, "t30"), first);
    // Gone at 40 % of the way, the others still on theirs.
    frames(&mut runtime, 2);
    let [_, leaves] = cards(&runtime, "t29");
    assert!(leaves.is_none_or(|one| one.opacity < 0.05));
    between(top(&runtime, "t28"), first + 2.0 * PITCH, first + PITCH);
    frames(&mut runtime, 8);
    at(top(&runtime, "t28"), first + PITCH);
    settle(&mut runtime);
    at(top(&runtime, "t28"), first + PITCH);
}

#[test]
fn a_row_that_leaves_takes_no_press_and_no_focus() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    let [x, y, width, height] = card(&runtime, "t29").rect;
    told(&mut runtime, |shell| put(shell, "t29", Section::Settled));
    frames(&mut runtime, 1);
    let [_, leaves] = cards(&runtime, "t29");
    let leaves = leaves.expect("it is leaving");
    assert!(leaves.inert, "{leaves:?}");
    for part in [0.1, 0.5, 0.9] {
        let hit = runtime.element_at(x + width / 2.0, y + height * part);
        let path = hit.map(|hit| hit.path().to_owned()).unwrap_or_default();
        assert!(!path.contains("/t29/"), "{path}");
    }
}

#[test]
fn a_thread_that_comes_is_seen_when_there_is_room() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    told(&mut runtime, |shell| put(shell, "t29", Section::Settled));
    settle(&mut runtime);
    let first = top(&runtime, "t30");
    told(&mut runtime, |shell| put(shell, "t29", Section::Active));
    frames(&mut runtime, 2);
    assert!(card(&runtime, "t29").opacity < 0.05);
    between(top(&runtime, "t28"), first + PITCH, first + 2.0 * PITCH);
    frames(&mut runtime, 5);
    let half = card(&runtime, "t29").opacity;
    assert!(half > 0.1 && half < 0.95, "{half}");
    frames(&mut runtime, 6);
    at(top(&runtime, "t28"), first + 2.0 * PITCH);
    assert!(card(&runtime, "t29").opacity > 0.95);
    settle(&mut runtime);
}

#[test]
fn a_thread_that_goes_to_the_top_does_not_slide_over_the_others() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    let first = top(&runtime, "t30");
    told(&mut runtime, |shell| pin(shell, "t27"));
    frames(&mut runtime, 2);
    let [comes, leaves] = cards(&runtime, "t27");
    let (comes, leaves) = (
        comes.expect("in its new place"),
        leaves.expect("in its old"),
    );
    assert!(comes.opacity < 0.05, "{comes:?}");
    // It drops in at the top.
    assert!(comes.rect[1] <= first && comes.rect[1] > first - 40.0);
    assert!(leaves.rect[1] > first + 2.0 * PITCH, "{leaves:?}");
    between(top(&runtime, "t30"), first, first + PITCH);
    frames(&mut runtime, 12);
    at(top(&runtime, "t27"), first);
    at(top(&runtime, "t30"), first + PITCH);
    settle(&mut runtime);
}

/// Every row of the list from its top, whatever it is, by its name in it.
fn lines(runtime: &Runtime<App>) -> Vec<(String, f32)> {
    let mut all: Vec<_> = { runtime.elements().into_iter() }
        .filter(|one| !one.exiting)
        .filter_map(|one| {
            // What is in the row glides; the row itself is at its new place at once.
            let (row, _) = one.path.rsplit_once('/')?;
            let (list, name) = row.rsplit_once('/')?;
            let (_, list) = list.rsplit_once('/')?;
            let lists = [
                "drafts",
                "threads",
                "shelves",
                "short-threads",
                "short-shelves",
            ];
            lists
                .contains(&list)
                .then(|| (name.to_owned(), one.rect[1]))
        })
        .collect();
    all.sort_by(|a, b| a.1.total_cmp(&b.1));
    all
}

/// The list counts with a height for each kind of row. Were one wrong, the rows below it would
/// jump by the difference before they glide.
#[test]
fn every_kind_of_row_starts_from_where_it_stood() {
    let cards = ["several", "folders", "folders-two-lines", "thread-groups"];
    let every = { cards.iter().map(|name| (*name, false)) }.chain([
        ("short-list", true),
        ("thread-groups", true),
        ("folders", true),
    ]);
    for (name, in_short) in every {
        let (mut runtime, _folder) = if in_short {
            let (runtime, folder) = short(name);
            (runtime, Some(folder))
        } else {
            (scene(name), None)
        };
        settle(&mut runtime);
        let stood = lines(&runtime);
        assert!(stood.len() > 2, "{name}: {stood:?}");
        let gone = {
            let main = runtime.state.main().expect("the main screen");
            let open = main.thread_id().map(str::to_owned);
            let mut rows = main.view.shell.threads.iter();
            let one = rows.find(|row| {
                Some(&row.id) != open.as_ref()
                    && row.section == Section::Active
                    && stood.iter().any(|one| one.0 == row.id)
            });
            one.expect("a thread of the list").id.clone()
        };
        told(&mut runtime, |shell| {
            if in_short {
                shell.threads.retain(|row| row.id != gone);
            } else {
                put(shell, &gone, Section::Settled);
            }
        });
        frames(&mut runtime, 1);
        let starts = lines(&runtime);
        let mut same = 0;
        for (row, top) in &starts {
            if let Some((_, was)) = stood.iter().find(|one| one.0 == *row) {
                assert!((top - was).abs() < 0.75, "{name}, {row}: {top}, not {was}");
                same += 1;
            }
        }
        assert!(same > 1, "{name}: {starts:?}");
        settle(&mut runtime);
        assert_ne!(lines(&runtime), stood);
    }
}

#[test]
fn a_list_that_is_read_further_down_stays_where_it_is() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    let list = list_rect(&runtime);
    runtime.wheel(list[0] + list[2] / 2.0, list[1] + 200.0, -500.0);
    settle(&mut runtime);
    let read = { (1..=30).rev() }
        .map(|at| format!("t{at}"))
        .find(|id| {
            cards(&runtime, id)[0]
                .as_ref()
                .is_some_and(|it| it.rect[1] > list[1])
        })
        .expect("a card");
    let stood = top(&runtime, &read);
    // One above everything that is seen leaves, then comes again.
    for section in [Section::Settled, Section::Active] {
        told(&mut runtime, |shell| put(shell, "t30", section));
        for _ in 0..14 {
            runtime.frame(FRAME);
            at(top(&runtime, &read), stood);
        }
        settle(&mut runtime);
    }
}

#[test]
fn a_whole_list_and_a_shelf_that_opens_do_not_move() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    let first = top(&runtime, "t30");
    told(&mut runtime, |shell| {
        put(shell, "t29", Section::Settled);
        shell.lists += 1;
    });
    frames(&mut runtime, 1);
    at(top(&runtime, "t28"), first + PITCH);
    settle(&mut runtime);

    // A shelf is opened by hand.
    let mut runtime = scene("several");
    settle(&mut runtime);
    let stood = lines(&runtime);
    runtime.click("Settled");
    frames(&mut runtime, 1);
    let first = lines(&runtime);
    settle(&mut runtime);
    assert_eq!(first, lines(&runtime));
    assert_ne!(first, stood);
}

/// The path of what is pressed by this name, or by this key.
fn pressed(runtime: &Runtime<App>, what: &str) -> String {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| {
        let name = one.accessible_name.as_deref().unwrap_or_default();
        let head = one.role == "button" && name.starts_with(what);
        one.key.as_deref() == Some(what) || head
    });
    one.unwrap_or_else(|| panic!("no {what}")).path
}

/// What the person folds and unfolds: all below it slides, however far, from where it stood.
#[test]
fn a_folder_that_folds_and_more_of_it_move() {
    for press in ["Lighthouse", "folder-more"] {
        let mut runtime = scene("folders");
        settle(&mut runtime);
        let stood = lines(&runtime);
        let path = pressed(&runtime, press);
        runtime.click(&path);
        frames(&mut runtime, 1);
        let starts = lines(&runtime);
        assert_ne!(starts.len(), stood.len(), "{press} did something");
        settle(&mut runtime);
        let ends = lines(&runtime);
        assert_ne!(ends, starts, "{press}");
        let top = |all: &[(String, f32)], row: &str| {
            let one = all.iter().find(|one| one.0 == row);
            one.map(|one| one.1)
        };
        let mut moved = 0;
        for (row, now) in &starts {
            let (Some(was), Some(to)) = (top(&stood, row), top(&ends, row)) else {
                continue;
            };
            if (to - was).abs() < 0.75 {
                at(*now, was);
                continue;
            }
            // A press is drawn at once: this is a sixtieth of a second later.
            let part = (now - was) / (to - was);
            assert!((0.02..0.3).contains(&part), "{press}, {row}: {part}");
            moved += 1;
        }
        assert!(moved > 1, "{press}: {starts:?}");
    }
}

/// A second press while the rows are on their way: they turn round where they are.
#[test]
fn a_group_that_is_opened_again_on_its_way_does_not_jump() {
    let (mut runtime, _folder) = short("thread-groups");
    let group = { names(&runtime).into_iter() }
        .find(|name| name.starts_with("group-"))
        .expect("a group");
    let places = |runtime: &Runtime<App>| {
        let all = names(runtime).into_iter();
        let all = all.map(|name| {
            let [_, y, ..] = rect(runtime, &name);
            (name, y)
        });
        all.collect::<Vec<_>>()
    };
    let stood = places(&runtime);
    let path = pressed(&runtime, &group);
    runtime.click(&path);
    frames(&mut runtime, 4);
    let on_the_way = places(&runtime);
    let path = pressed(&runtime, &group);
    runtime.click(&path);
    frames(&mut runtime, 1);
    let turned = places(&runtime);
    // Those that fade are new in their place; the others go on from where they were.
    let faint = |runtime: &Runtime<App>, name: &str| {
        cards(runtime, name)[0]
            .as_ref()
            .is_some_and(|one| one.opacity < 0.05)
    };
    for (name, was) in &on_the_way {
        let now = turned.iter().find(|one| one.0 == *name);
        if let Some((_, now)) = now.filter(|_| !faint(&runtime, name)) {
            assert!((now - was).abs() < 20.0, "{name}: {now}, not {was}");
        }
    }
    settle(&mut runtime);
    assert_eq!(places(&runtime), stood);
}

#[test]
fn the_short_list_moves_as_the_cards_do() {
    let (mut runtime, _folder) = short("short-list");
    let all = names(&runtime);
    let leaves = under(&runtime, "section-Needs you");
    let place = all.iter().position(|name| *name == leaves);
    let next = all[place.expect("a row") + 1].clone();
    let (from, to) = (rect(&runtime, &next)[1], rect(&runtime, &leaves)[1]);
    told(&mut runtime, |shell| {
        shell.threads.retain(|row| row.id != leaves);
    });
    frames(&mut runtime, 1);
    at(rect(&runtime, &next)[1], from);
    frames(&mut runtime, 3);
    between(rect(&runtime, &next)[1], from, to);
    frames(&mut runtime, 8);
    at(rect(&runtime, &next)[1], to);
    settle(&mut runtime);
    at(rect(&runtime, &next)[1], to);
}

/// Its rows are folded away: nothing changes its place but the headings.
#[test]
fn a_folder_that_a_server_brings_to_the_top_goes_there_as_a_row_does() {
    let mut runtime = scene("folders-closed");
    settle(&mut runtime);
    let stood = lines(&runtime);
    told(&mut runtime, |shell| {
        let project = shell.projects.iter_mut().find(|one| one.id == "p2");
        Arc::make_mut(project.expect("the project")).pinned = true;
    });
    frames(&mut runtime, 1);
    let starts = lines(&runtime);
    let went = |all: &[(String, f32)]| -> Vec<String> {
        let gone = |name: &str| stood.iter().all(|one| one.0 != name);
        let new = all.iter().filter(|one| gone(&one.0));
        new.map(|one| one.0.clone()).collect()
    };
    let went = went(&starts);
    assert!(!went.is_empty(), "{stood:?} {starts:?}");
    for (name, was) in &starts {
        if let Some((_, stood)) = stood.iter().find(|one| one.0 == *name) {
            at(*was, *stood);
        }
    }
    let seen = |runtime: &Runtime<App>, name: &str| {
        let mut all = runtime.elements().into_iter();
        let row = all.find(|one| one.path.ends_with(&format!("/{name}")));
        row.expect("the row").opacity
    };
    for name in &went {
        assert!(
            seen(&runtime, name) < 0.05,
            "{name} stands among the others"
        );
    }
    settle(&mut runtime);
    for name in &went {
        assert!(seen(&runtime, name) > 0.95, "{name}");
    }
}

/// What was found stands there, and the list behind it asks for no picture.
#[test]
fn a_list_that_is_searched_does_not_move() {
    let mut runtime = searching("lamp");
    told(&mut runtime, |shell| put(shell, "t2", Section::Settled));
    frames(&mut runtime, 1);
    let formulas = rune_kit::math::Client::default();
    for _ in 0..2 {
        formulas.changed();
        runtime.update(|app, tx| {
            app::poll(app, 0.0, tx);
        });
        frames(&mut runtime, 1);
    }
    assert!(rests(&mut runtime, &formulas), "nothing is new any more");
}

/// No server says that a snooze is over.
#[test]
fn a_thread_that_wakes_by_the_clock_comes_as_any_other() {
    thread_local! {
        static LATER: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
    }
    let tall = (1400.0, 1700.0);
    let (mut runtime, _folder) = short_in("short-list", tall, || {
        talia_native::scenes::NOW + LATER.get()
    });
    let stood = names(&runtime);
    LATER.set(24 * 60 * 60 * 1000);
    runtime.update(|app, tx| {
        app::poll(app, 0.0, tx);
    });
    frames(&mut runtime, 1);
    assert_ne!(names(&runtime), stood);
    let faint = |runtime: &Runtime<App>| {
        let [woke, _] = cards(runtime, "t21");
        woke.expect("the row").opacity
    };
    assert!(faint(&runtime) < 0.05, "it is still to be seen");
    settle(&mut runtime);
    assert!(faint(&runtime) > 0.95);
}

/// A new thread that something is written in has a row above the cards, which make room for it.
#[test]
fn a_draft_that_is_discarded_lets_the_cards_close_up() {
    let mut runtime = scene("drafts");
    settle(&mut runtime);
    // From its top: a list that is read further down stays where it is.
    let [x, y, width, _] = list_rect(&runtime);
    runtime.wheel(x + width / 2.0, y + 200.0, 9_000.0);
    settle(&mut runtime);
    let stood = lines(&runtime);
    let (first, _) = stood[0].clone();
    assert!(first.starts_with("draft-"), "{stood:?}");
    let below = { stood.iter() }
        .find(|(name, _)| !name.starts_with("draft-"))
        .expect("a card")
        .clone();
    let id = first.trim_start_matches("draft-").to_owned();
    runtime.update(|app, _| {
        app.main_mut().expect("the main screen").discard_draft(&id);
    });
    let top = |runtime: &Runtime<App>| {
        let all = lines(runtime);
        let one = all.into_iter().find(|one| one.0 == below.0);
        one.expect("the card").1
    };
    frames(&mut runtime, 1);
    at(top(&runtime), below.1);
    frames(&mut runtime, 3);
    between(top(&runtime), below.1, below.1 - PITCH);
    settle(&mut runtime);
    at(top(&runtime), below.1 - PITCH);
}

/// The pencil of a draft that is left behind comes before the title, which stands there once in every
/// frame: none fades under the other.
#[test]
fn the_pencil_of_a_draft_does_not_double_the_title() {
    for (name, whole) in [("several", true), ("folders", false)] {
        let mut runtime = scene(name);
        if whole {
            full_list(&mut runtime, &[]);
        }
        settle(&mut runtime);
        let list = list_rect(&runtime);
        let in_sight = lines(&runtime).into_iter().filter(|(row, y)| {
            let main = runtime.state.main().expect("the main screen");
            (list[1]..list[1] + list[3] - 80.0).contains(y)
                && main.view.shell.threads.iter().any(|one| one.id == *row)
        });
        let rows: Vec<_> = in_sight.map(|(row, _)| row).take(2).collect();
        let [left, other] = &rows[..] else {
            panic!("{name}: two threads in sight, not {rows:?}");
        };
        let open = |runtime: &mut Runtime<App>, thread: &str| {
            runtime.update(|app, _| {
                let main = app.main_mut().expect("the main screen");
                main.open_thread(thread);
            });
        };
        open(&mut runtime, left);
        settle(&mut runtime);
        crate::machines::write(&mut runtime, "ab");
        settle(&mut runtime);
        let main = runtime.state.main().expect("the main screen");
        let threads = &main.view.shell.threads;
        let title = threads.iter().find(|row| row.id == *left);
        let title = title.expect("its row").title.clone();
        let drawn = |runtime: &Runtime<App>| {
            let all = runtime.elements().into_iter();
            let here = all.filter(|one| one.rect[0] < list[0] + list[2]);
            here.filter(|one| one.text.as_deref() == Some(title.as_str()))
                .count()
        };
        let pencils = |runtime: &Runtime<App>| {
            let all = runtime.elements().into_iter();
            all.filter(|one| one.key.as_deref() == Some("unsent"))
                .count()
        };
        let stood = drawn(&runtime);
        assert!(stood > 0, "{name}: {title} is in the list");
        let had = pencils(&runtime);
        open(&mut runtime, other);
        for frame in 0..20 {
            frames(&mut runtime, 1);
            assert_eq!(drawn(&runtime), stood, "{name}, frame {frame}");
        }
        settle(&mut runtime);
        assert_eq!(pencils(&runtime), had + 1, "{name}");
    }
}

/// The two lists have the same threads, and have nothing to do with each other.
#[test]
fn another_list_does_not_move() {
    let (mut runtime, _folder) = short("short-list");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference("sidebarThreadList", "cards".into());
    });
    frames(&mut runtime, 1);
    let first = lines(&runtime);
    assert!(first.len() > 2, "{first:?}");
    settle(&mut runtime);
    assert_eq!(first, lines(&runtime));
}

/// Another name would take the keyboard from it.
#[test]
fn a_row_whose_title_is_typed_in_keeps_the_keyboard() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    right_click(&mut runtime, "t28");
    choose(&mut runtime, "Rename…");
    let typed = |runtime: &mut Runtime<App>, letter: &str| {
        runtime.key(KeyEvent::from(Key::Text(letter.to_owned())));
        settle(runtime);
        let main = runtime.state.main().expect("the main screen");
        main.renaming()
            .expect("the title is typed")
            .text
            .text
            .to_string()
    };
    let before = typed(&mut runtime, "a");
    let first = top(&runtime, "t30");
    told(&mut runtime, |shell| pin(shell, "t28"));
    frames(&mut runtime, 1);
    let there = |runtime: &Runtime<App>| ["t28", "t30", "t29"].map(|id| top(runtime, id));
    let landed = there(&runtime);
    at(landed[0], first);
    at(landed[1], first + PITCH);
    settle(&mut runtime);
    assert_eq!(there(&runtime), landed);
    assert_eq!(typed(&mut runtime, "b"), format!("{before}b"));
}

/// A thread is settled elsewhere in the moment in which it is opened, while the list is read at its
/// top. One that is open already is not followed.
#[test]
fn a_thread_that_is_opened_is_found_where_it_goes() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    told(&mut runtime, |shell| put(shell, "t9", Section::Settled));
    settle(&mut runtime);
    let list = list_rect(&runtime);
    let (x, y) = (list[0] + list[2] / 2.0, list[1] + 200.0);
    runtime.wheel(x, y, -9_000.0);
    settle(&mut runtime);
    runtime.click("Settled");
    settle(&mut runtime);
    runtime.wheel(x, y, 9_000.0);
    settle(&mut runtime);
    runtime.pointer_move(list[0] + list[2] + 200.0, list[1] + 200.0);
    settle(&mut runtime);
    let open = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.thread_id().expect("a thread").to_owned()
    };
    let was = open(&mut runtime);
    let seen = |runtime: &Runtime<App>, open: &str| {
        let [_, y, _, h] = list_rect(runtime);
        let mut all = lines(runtime).into_iter();
        all.any(|(name, top)| name.split('~').next() == Some(open) && top >= y - 0.5 && top < y + h)
    };
    assert!(!seen(&runtime, &was), "{was} is further down");
    told(&mut runtime, |shell| put(shell, &was, Section::Settled));
    settle(&mut runtime);
    assert!(!seen(&runtime, &was), "{:?}", lines(&runtime));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.open_thread("t12");
    });
    told(&mut runtime, |shell| put(shell, "t12", Section::Settled));
    settle(&mut runtime);
    assert!(seen(&runtime, "t12"), "{:?}", lines(&runtime));
}

#[test]
fn with_reduced_motion_the_list_changes_at_once() {
    let mut runtime = scene("several");
    runtime.set_system_reduced_motion(true);
    full_list(&mut runtime, &[]);
    let first = top(&runtime, "t30");
    told(&mut runtime, |shell| put(shell, "t29", Section::Settled));
    frames(&mut runtime, 1);
    at(top(&runtime, "t28"), first + PITCH);
    let [stays, leaves] = cards(&runtime, "t29");
    assert!(stays.is_none() && leaves.is_none());
}

/// Nobody looks: the list is where it goes with the first picture, and no other is asked for.
#[test]
fn a_window_without_the_eyes_draws_no_movement() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    let first = top(&runtime, "t30");
    runtime.window_focus(false);
    settle(&mut runtime);
    told(&mut runtime, |shell| put(shell, "t29", Section::Settled));
    frames(&mut runtime, 1);
    at(top(&runtime, "t28"), first + PITCH);
    let [stays, leaves] = cards(&runtime, "t29");
    assert!(stays.is_none() && leaves.is_none());
    assert!(!runtime.frame(FRAME), "it asks for more pictures");
}

/// Of a list of thousands only what is seen is built, also while it moves.
#[test]
fn a_list_of_thousands_moves_as_a_short_one_does() {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    told(&mut runtime, |shell| {
        let one = shell.threads.last().expect("a thread").clone();
        shell.threads.extend((0..4_000).map(|at| {
            let mut one = one.clone();
            Arc::make_mut(&mut one).id = format!("more{at}");
            one
        }));
        shell.lists += 1;
    });
    settle(&mut runtime);
    let first = top(&runtime, "t30");
    told(&mut runtime, |shell| put(shell, "t29", Section::Settled));
    for frame in 0..14 {
        runtime.frame(FRAME);
        let rows = { runtime.elements().into_iter() }
            .filter(|one| one.role == "listitem")
            .count();
        assert!(rows < 60, "{rows} rows in picture {frame}");
        if frame == 2 {
            between(top(&runtime, "t28"), first + 2.0 * PITCH, first + PITCH);
        }
    }
    settle(&mut runtime);
    at(top(&runtime, "t28"), first + PITCH);
}

/// What the person is about to press stands still while the list beside it moves, also where the
/// same news change what is above it.
#[test]
fn an_approval_does_not_move_with_the_list() {
    let mut runtime = scene("approval");
    let approve = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| {
            let name = one.accessible_name.as_deref().unwrap_or_default();
            one.role == "button" && name.starts_with("Approve")
        });
        one.expect("Approve")
    };
    let gone = {
        let main = runtime.state.main().expect("the main screen");
        let open = main.thread_id().map(str::to_owned);
        let mut rows = main.view.shell.threads.iter();
        let one = rows.find(|row| row.section == Section::Active && Some(&row.id) != open.as_ref());
        one.expect("another thread").id.clone()
    };
    told(&mut runtime, |shell| put(shell, &gone, Section::Settled));
    for _ in 0..14 {
        runtime.frame(FRAME);
        let one = approve(&runtime);
        assert_eq!(one.rect, one.target);
    }
}
