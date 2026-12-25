//! Escape closes what lies on top, and stops the running turn only when nothing does
//! (`useChatShortcuts.ts`, `ESCAPE_LAYER_SELECTOR`).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::app::palette::Page;
use talia_native::pull_review_scenes::{edit_detail, talk_activity};
use talia_native::{SIZE, issues_scenes, scenes};
use talia_native_client::shell::ThreadState;
use talia_native_client::thread::{RunStatus, RunTimes};

use crate::walk::{STACK, controls, name};
use crate::window::stops_of;
use crate::{scene_in, settle, still};

/// What lies over the window: a menu, a list, a dialog, or whatever else is new on its outermost
/// level. A notice and the words about a button stop nothing in the web app either.
fn layers(runtime: &Runtime<App>) -> BTreeSet<String> {
    { runtime.elements().into_iter() }
        .filter(|one| !one.exiting && one.role != "tooltip")
        .filter(|one| !one.path.starts_with("#0/notices"))
        .filter(|one| {
            one.path.matches('/').count() == 1
                || matches!(one.role, "menu" | "listbox" | "dialog" | "alertdialog")
        })
        .map(|one| one.path)
        .collect()
}

fn stops(runtime: &Runtime<App>) -> usize {
    let thread = runtime.state.main().and_then(|main| main.thread_id());
    thread.map_or(0, |thread| stops_of(runtime, thread).len())
}

/// The scene with one control pressed.
fn pressed(screen: &str, size: (f32, f32), control: &ElementInfo) -> Option<Runtime<App>> {
    let mut runtime = scene_in(screen, size, || scenes::NOW);
    runtime.try_click(&control.path).ok()?;
    settle(&mut runtime);
    Some(runtime)
}

/// Presses every control of the scene, then Escape. The controls after which the turn was stopped
/// although something they opened lay over it.
fn stopped_under_something(screen: &str, size: (f32, f32)) -> BTreeSet<String> {
    let first = scene_in(screen, size, || scenes::NOW);
    let before = layers(&first);
    let mut wrong = BTreeSet::new();
    for control in controls(&first).iter().filter(|one| !one.disabled) {
        // With the keyboard where the press left it, and in the message field.
        for writing in [false, true] {
            let Some(mut runtime) = pressed(screen, size, control) else {
                continue;
            };
            if writing {
                runtime.update(|app, _| {
                    if let Some(main) = app.main_mut() {
                        main.draft.focused = true;
                    }
                });
                settle(&mut runtime);
            }
            let open: Vec<_> = layers(&runtime).difference(&before).cloned().collect();
            if open.is_empty() {
                continue;
            }
            let asked = stops(&runtime);
            runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut runtime);
            let left = layers(&runtime);
            let stays: Vec<_> = open.iter().filter(|one| left.contains(*one)).collect();
            let stopped = stops(&runtime) > asked;
            println!(
                "{screen} {}: {} writing={writing} stopped={stopped} open={open:?} stays={stays:?}",
                size.0,
                name(control)
            );
            if stopped {
                wrong.insert(format!("{} (writing: {writing})", name(control)));
            }
        }
    }
    wrong
}

#[test]
fn escape_closes_what_a_press_opened_and_the_turn_goes_on() {
    for size in [SIZE, (900.0, SIZE.1)] {
        let wrong = stopped_under_something("queue", size);
        assert!(wrong.is_empty(), "{} wide: {wrong:#?}", size.0);
    }
}

/// The open lists, menus and dialogs. In the web app too Escape stops the turn beside the
/// questions of a page in the browser (not the list of its choices), a card under the pointer and what the search of the threads
/// found: none of them is in `ESCAPE_LAYER_SELECTOR`.
fn lists_of(runtime: &Runtime<App>) -> BTreeSet<String> {
    let beside = |path: &str| {
        let last = path.rsplit('/').next().unwrap_or_default();
        matches!(last, "browser-files" | "browser-sign-in" | "browser-dialog")
            || path.contains("-card-card")
            || path.ends_with("/thread-list/found")
    };
    { runtime.elements().into_iter() }
        .filter(|one| !one.exiting)
        .filter(|one| matches!(one.role, "menu" | "listbox" | "dialog" | "alertdialog"))
        .map(|one| one.path)
        .filter(|path| !beside(path))
        .collect()
}

/// A turn of the open thread runs, whatever the scene shows. False where no thread is open.
pub(crate) fn run_a_turn(runtime: &mut Runtime<App>) -> bool {
    runtime.update(|app, _| {
        let Some(main) = app.main_mut() else { return };
        let Some(thread) = &mut main.view.thread else {
            return;
        };
        Arc::make_mut(thread).runs = [RunTimes {
            id: "r1".into(),
            status: RunStatus::Running,
            started: Some(scenes::NOW - 83_000),
            completed: None,
            stop_asked: false,
            limited: false,
            retry_preparation: false,
            ended: false,
        }]
        .into();
        let id = thread.id.clone();
        let shell = Arc::make_mut(&mut main.view.shell);
        for row in &mut shell.threads {
            if row.id == id {
                let row = Arc::make_mut(row);
                row.state = ThreadState::Working;
                row.turn_over = false;
            }
        }
    });
    settle(runtime);
    let main = runtime.state.main();
    main.is_some_and(|main| main.is_running() && main.new_draft().is_none())
}

/// Presses what has not been pressed in another scene, then Escape: the presses after which the
/// turn was stopped although a list, menu or dialog stood open, how many had opened one, and
/// whether Escape stopped the turn before any press, with nothing open.
fn stopped_under_a_list(
    screen: &str,
    taken: &Mutex<BTreeSet<String>>,
) -> (BTreeSet<String>, usize, bool) {
    // Whether controls keep their places is asked by other tests.
    let settled = |runtime: &mut Runtime<App>| {
        still::forget();
        settle(runtime);
        still::forget();
    };
    let escape = |runtime: &mut Runtime<App>| {
        let asked = stops(runtime);
        runtime.key(KeyEvent::from(Key::Escape));
        settled(runtime);
        stops(runtime) > asked
    };
    let open = || {
        still::forget();
        let mut runtime = scene_in(screen, SIZE, || scenes::NOW);
        still::forget();
        run_a_turn(&mut runtime).then_some(runtime)
    };
    let mut wrong = BTreeSet::new();
    let mut lists = 0;
    let Some(mut first) = open() else {
        return (wrong, lists, false);
    };
    let before = lists_of(&first);
    let all = controls(&first);
    let stopped = escape(&mut first);
    if stopped && !before.is_empty() {
        wrong.insert(format!("{screen}: as it stands, under {before:?}"));
    } else if !stopped && before.is_empty() {
        // A page or the settings stand in front of the thread: Escape is not for its turn there.
        return (wrong, lists, false);
    }
    for control in all.iter().filter(|one| !one.disabled) {
        // The third thread's button opens the same as the first one's.
        let kind = name(control).replace(|one: char| one.is_ascii_digit(), "");
        if !taken.lock().expect("no sweep fails with it").insert(kind) {
            continue;
        }
        let Some(mut runtime) = open() else { continue };
        if runtime.try_click(&control.path).is_err() {
            continue;
        }
        settled(&mut runtime);
        let opened: Vec<_> = lists_of(&runtime).difference(&before).cloned().collect();
        if opened.is_empty() {
            continue;
        }
        lists += 1;
        let deeper = |runtime: &Runtime<App>| {
            let open = runtime.state.main().and_then(|main| main.palette());
            open.is_some_and(|palette| palette.page != Page::Root)
        };
        let inside = deeper(&runtime);
        let mut stopped = escape(&mut runtime);
        // In a list the palette opened, such as "New thread in…", the first Escape goes back to
        // the palette and the next closes it (`handleSubmenuEscape`).
        if inside && !stopped && !deeper(&runtime) {
            stopped = escape(&mut runtime);
        }
        let left = lists_of(&runtime);
        if stopped || opened.iter().all(|one| left.contains(one)) {
            let said = format!("{screen}: {} opened {opened:?}", name(control));
            let said = format!(
                "{said}, and Escape {}",
                if stopped {
                    "stopped the turn"
                } else {
                    "left it"
                }
            );
            println!("WRONG {said}");
            wrong.insert(said);
        }
    }
    println!("{screen}: {lists}");
    (wrong, lists, stopped && before.is_empty())
}

/// Every scene, so that a new list cannot be forgotten: what is open hears Escape with
/// `El::on_escape`, wherever the keyboard is.
#[test]
fn whatever_list_is_open_escape_does_not_stop_the_turn() {
    let taken = &Mutex::new(BTreeSet::new());
    let next = &AtomicUsize::new(0);
    let screens: Vec<_> = { scenes::ALL.iter() }
        .map(|(screen, _)| *screen)
        .filter(|screen| !screen.ends_with("dark") && *screen != "very-long")
        .collect();
    let workers = std::thread::available_parallelism().map_or(2, |all| all.get().min(4));
    let found: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers)
            .map(|_| {
                let sweep = || {
                    let mut found = (BTreeSet::new(), 0, 0);
                    while let Some(screen) = screens.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let (wrong, lists, bare) = stopped_under_a_list(screen, taken);
                        found.0.extend(wrong);
                        found.1 += lists;
                        found.2 += usize::from(bare);
                    }
                    found
                };
                let thread = std::thread::Builder::new().stack_size(STACK);
                thread.spawn_scoped(scope, sweep).expect("a thread")
            })
            .collect();
        { threads.into_iter() }
            .map(|thread| thread.join().expect("a sweep"))
            .collect()
    });
    let lists: usize = found.iter().map(|(_, lists, _)| lists).sum();
    let bare: usize = found.iter().map(|(_, _, bare)| bare).sum();
    let wrong: BTreeSet<_> = found.into_iter().flat_map(|(wrong, ..)| wrong).collect();
    println!("{lists} lists, menus and dialogs were opened; {bare} scenes stop with nothing open");
    assert!(lists > 100, "{lists}");
    assert!(bare > 20, "{bare}");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Escape, with the keyboard in the message field first when `writing`. Whether it stopped the
/// turn.
fn escape(runtime: &mut Runtime<App>, writing: bool) -> bool {
    if writing {
        runtime.update(|app, _| app.main_mut().expect("a screen").draft.focused = true);
        settle(runtime);
    }
    let asked = stops(runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(runtime);
    stops(runtime) > asked
}

#[test]
fn escape_closes_the_details_card_over_the_window_before_it_stops_the_turn() {
    let open = |runtime: &Runtime<App>| runtime.find("details").is_some();
    // Two panes side by side, and a window without room for the card.
    for (size, panes) in [(SIZE, 2), ((900.0, SIZE.1), 1)] {
        for writing in [false, true] {
            let case = format!("{panes} panes, writing: {writing}");
            let mut runtime = scene_in("queue", size, || scenes::NOW);
            if panes == 2 {
                runtime.click("changes");
                settle(&mut runtime);
                let main = runtime.state.main().expect("a screen");
                assert_eq!(main.panes().len(), 2);
            }
            assert!(!open(&runtime), "{case}");
            runtime.click("details-toggle");
            settle(&mut runtime);
            assert!(open(&runtime), "{case}");
            assert!(!escape(&mut runtime, writing), "{case}: the turn goes on");
            assert!(!open(&runtime), "{case}: the card is closed");
            // With nothing open it stops the turn, as before.
            assert!(escape(&mut runtime, true), "{case}");
        }
    }
}

#[test]
fn in_a_narrow_window_escape_puts_the_panel_away_and_the_turn_goes_on() {
    let mut runtime = scene_in("queue", (760.0, SIZE.1), || scenes::NOW);
    let field = |runtime: &Runtime<App>| runtime.find("message").is_some();
    for _ in 0..2 {
        assert!(field(&runtime));
        runtime.update(|app, _| app.main_mut().expect("a screen").open_diff());
        settle(&mut runtime);
        assert!(!field(&runtime), "the panel has the window");
        assert!(!escape(&mut runtime, false), "the turn goes on");
        assert!(field(&runtime), "the conversation is back");
    }
    // The card first, then the panel under it.
    runtime.click("details-toggle");
    settle(&mut runtime);
    runtime.click("changes");
    settle(&mut runtime);
    assert!(!field(&runtime));
    let card = |runtime: &Runtime<App>| runtime.find("details").is_some();
    for _ in 0..2 {
        if !field(&runtime) || card(&runtime) {
            let before = (field(&runtime), card(&runtime));
            assert!(!escape(&mut runtime, false), "{before:?}: the turn goes on");
            assert_ne!((field(&runtime), card(&runtime)), before, "one is closed");
        }
    }
    assert!(field(&runtime) && !card(&runtime));
    assert!(escape(&mut runtime, true), "nothing is open");
}

/// The page's lists lie at the window's root, in no pane: with the thread's pane beside the page
/// they were looked for in the page's pane, and the keyboard stayed where it was.
#[test]
fn a_list_of_the_pull_request_beside_a_running_thread_takes_the_keyboard_and_escape() {
    const LINK: &str = "https://github.com/harbour/lighthouse/pull/44";
    let mut wrong = Vec::new();
    for (opener, list, held) in [
        ("pull-labels", "pick-menu", "pick-search"),
        ("pull-reviewers", "pick-menu", "pick-search"),
        ("pull-methods", "pull-methods-menu", "pull-method:"),
    ] {
        // The keyboard where the list put it, and nowhere.
        for nowhere in [false, true] {
            let mut runtime = scene_in("links", SIZE, || scenes::NOW);
            assert!(run_a_turn(&mut runtime), "a turn runs");
            runtime.click(LINK);
            settle(&mut runtime);
            let main = runtime.state.main_mut().expect("a screen");
            assert_eq!(main.panes().len(), 2, "the page is beside the thread");
            for (method, answer) in [
                ("pullRequests.detail", edit_detail()),
                ("pullRequests.activity", talk_activity()),
            ] {
                issues_scenes::answer(main, method, Ok(answer));
            }
            settle(&mut runtime);
            if opener == "pull-reviewers" {
                runtime.click("pull-reviews");
                settle(&mut runtime);
            }
            let (x, y) = runtime
                .find(opener)
                .unwrap_or_else(|| panic!("no {opener}"));
            if !(100.0..750.0).contains(&y) {
                runtime.wheel(x, 450.0, 450.0 - y);
                settle(&mut runtime);
            }
            runtime.click(opener);
            settle(&mut runtime);
            assert!(runtime.find(list).is_some(), "{opener} opens {list}");
            let all = runtime.elements();
            let has = { all.iter() }
                .any(|one| one.focused && one.path.split('/').any(|part| part.starts_with(held)));
            if !has {
                wrong.push(format!("{opener}: the list has not the keyboard"));
            }
            if held == "pick-search" {
                runtime.key(KeyEvent::from(Key::Text("l".to_owned())));
                settle(&mut runtime);
                let main = runtime.state.main().expect("a screen");
                if main.pull_picker_query().text != "l" {
                    wrong.push(format!("{opener}: the letter is not in the search"));
                }
            }
            if nowhere {
                runtime.update(|_, tx| tx.blur());
                settle(&mut runtime);
                let left = { runtime.elements().into_iter() }.find(|one| one.focused);
                assert!(left.is_none(), "{opener}: {left:?}");
            }
            if escape(&mut runtime, false) {
                wrong.push(format!("{opener}, nowhere {nowhere}: the turn is stopped"));
            }
            if runtime.find(list).is_some() {
                wrong.push(format!("{opener}, nowhere {nowhere}: the list stays"));
            }
            // The next one is for the turn, as before.
            if wrong.is_empty() {
                assert!(escape(&mut runtime, true), "{opener}: nothing is open");
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// `rightPanelLayout.ts`: up to 980 points the web app's panel is a sheet, which Escape closes.
/// With the keyboard in the message Escape is the turn's, as there with the sheet closed.
#[test]
fn escape_puts_a_docked_panel_away_where_the_web_app_has_a_sheet() {
    for (wide, sheet) in [(800.0, true), (980.0, true), (981.0, false)] {
        let mut runtime = scene_in("queue", (wide, SIZE.1), || scenes::NOW);
        let panes = |runtime: &Runtime<App>| runtime.state.main().expect("a screen").panes().len();
        runtime.update(|app, _| app.main_mut().expect("a screen").open_diff());
        settle(&mut runtime);
        assert_eq!(panes(&runtime), 2, "{wide}: beside the conversation");
        assert!(runtime.find("message").is_some(), "{wide}");
        assert_eq!(escape(&mut runtime, false), !sheet, "{wide}");
        assert_eq!(panes(&runtime), if sheet { 1 } else { 2 }, "{wide}");
    }
    let mut runtime = scene_in("queue", (900.0, SIZE.1), || scenes::NOW);
    runtime.update(|app, _| app.main_mut().expect("a screen").open_diff());
    settle(&mut runtime);
    runtime.click("message");
    settle(&mut runtime);
    assert!(escape(&mut runtime, false), "the message has the keyboard");
}

/// The list of servers folds out in the sidebar and may stay open while one works.
#[test]
fn escape_closes_the_list_of_servers_while_the_keyboard_is_there() {
    let mut runtime = scene_in("queue", SIZE, || scenes::NOW);
    let open = |runtime: &Runtime<App>| runtime.find("environment-list").is_some();
    runtime.click("environments");
    settle(&mut runtime);
    assert!(open(&runtime));
    assert!(!escape(&mut runtime, false), "the turn goes on");
    assert!(!open(&runtime), "the list is closed");
    runtime.click("environments");
    settle(&mut runtime);
    runtime.click("message");
    settle(&mut runtime);
    assert!(escape(&mut runtime, false), "the message has the keyboard");
    assert!(open(&runtime));
}
