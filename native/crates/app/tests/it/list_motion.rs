//! The list of threads moves where a server's news change it (`Sidebar.motion.ts`), on Rune's own
//! clock: what is seen at the start, in the middle and at the end.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::{self, App};
use talia_native_client::shell::{Section, ShellView};

use crate::threads::{choose, right_click};
use crate::tidy::{full_list, list_rect};
use crate::{FRAME, scene, settle};

/// From one card to the next.
const PITCH: f32 = 83.0;

/// A server tells of a change, as the window hears it.
fn told(runtime: &mut Runtime<App>, change: impl FnOnce(&mut ShellView)) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        change(Arc::make_mut(&mut view.shell));
        main.show_at_once(view);
        app::poll(app, 0.0, tx);
    });
}

fn put(shell: &mut ShellView, id: &str, section: Section) {
    let row = { shell.threads.iter_mut() }.find(|row| row.id == id);
    Arc::make_mut(row.expect("the thread")).section = section;
}

/// It goes to the top.
fn pin(shell: &mut ShellView, id: &str) {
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
            let list = list.ends_with("/threads") || list.ends_with("/shelves");
            list.then(|| (name.to_owned(), one.rect[1]))
        })
        .collect();
    all.sort_by(|a, b| a.1.total_cmp(&b.1));
    all
}

/// The list counts with a height for each kind of row. Were one wrong, the rows below it would
/// jump by the difference before they glide.
#[test]
fn every_kind_of_row_starts_from_where_it_stood() {
    for name in ["several", "folders", "folders-two-lines", "thread-groups"] {
        let mut runtime = scene(name);
        settle(&mut runtime);
        let stood = lines(&runtime);
        assert!(stood.len() > 2, "{name}: {stood:?}");
        let gone = {
            let main = runtime.state.main().expect("the main screen");
            let open = main.thread_id().map(str::to_owned);
            let mut rows = main.view.shell.threads.iter();
            let one = rows.find(|row| {
                // A pinned card is so tall that the short rows below it would fade, as in the web app.
                let id = Some(&row.id) != open.as_ref() && !row.pinned;
                id && row.section == Section::Active && stood.iter().any(|one| one.0 == row.id)
            });
            one.expect("a thread of the list").id.clone()
        };
        told(&mut runtime, |shell| put(shell, &gone, Section::Settled));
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

/// What the person does lands at once, and every row that stays keeps its name.
#[test]
fn a_folder_that_folds_and_more_of_it_land_at_once() {
    for press in ["Lighthouse", "folder-more"] {
        let mut runtime = scene("folders");
        settle(&mut runtime);
        let stood = lines(&runtime);
        let path = { runtime.elements().into_iter() }
            .find(|one| {
                let name = one.accessible_name.as_deref().unwrap_or_default();
                let head = one.role == "button" && name.starts_with(press);
                one.key.as_deref() == Some(press) || head
            })
            .unwrap_or_else(|| panic!("no {press}"))
            .path;
        runtime.click(&path);
        frames(&mut runtime, 1);
        let first = lines(&runtime);
        assert_ne!(first.len(), stood.len(), "{press} did something");
        assert!(
            first.iter().all(|(name, _)| !name.contains('~')),
            "{first:?}"
        );
        settle(&mut runtime);
        assert_eq!(first, lines(&runtime), "{press}");
    }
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

/// The thread on the screen is settled elsewhere, while the list is read at its top.
#[test]
fn the_open_thread_is_found_where_it_goes() {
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
    let open = {
        let main = runtime.state.main().expect("the main screen");
        main.thread_id().expect("a thread").to_owned()
    };
    let seen = |runtime: &Runtime<App>| {
        let [_, y, _, h] = list_rect(runtime);
        let mut all = lines(runtime).into_iter();
        all.any(|(name, top)| {
            name.split('~').next() == Some(&*open) && top >= y - 0.5 && top < y + h
        })
    };
    assert!(!seen(&runtime), "{open} is further down");
    told(&mut runtime, |shell| put(shell, &open, Section::Settled));
    settle(&mut runtime);
    assert!(seen(&runtime), "{:?}", lines(&runtime));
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
