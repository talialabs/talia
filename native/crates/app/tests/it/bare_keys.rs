//! A key without ⌘ or Ctrl answers, sends or stops only where it is plainly for the conversation:
//! not under a menu or a dialog, and not in another pane (`ComposerPendingUserInputPanel.tsx`).

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, scenes};
use talia_native_client::thread::{Item, ThreadView};

use crate::panes::{both, main_mut};
use crate::threads::{choose, right_click};
use crate::walk::{STACK, controls, name};
use crate::window::main_of;
use crate::{is_long, scene, scene_in, settle, still};

fn press(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

/// The question has stood for long enough to be answered by a key (`Main::question_settled`), so
/// that it is what lies over it that holds a digit back.
fn digit(runtime: &mut Runtime<App>, digit: &str) {
    runtime.frame(1.0);
    press(runtime, Key::Text(digit.to_owned()));
}

/// The question of the scene "question" waits in the open thread. False where none can be shown.
fn ask(runtime: &mut Runtime<App>) -> bool {
    thread_local! {
        static ASKED: Arc<Item> = {
            let other = scene("question");
            let thread = main_of(&other).thread().expect("a thread");
            let found = thread.items.iter().find(|item| item.id == "limit");
            Arc::clone(found.expect("the question"))
        };
    }
    runtime.update(|app, _| {
        let Some(main) = app.main_mut() else { return };
        let mut view = main.view.clone();
        let Some(thread) = view.thread.as_deref().cloned() else {
            return;
        };
        let mut items = thread.items.to_vec();
        items.push(ASKED.with(Arc::clone));
        view.thread = Some(Arc::new(ThreadView {
            items: items.into(),
            ..thread
        }));
        main.show_at_once(view);
    });
    settle(runtime);
    state(runtime).is_some()
}

/// Which of the open thread's questions is shown, and what is picked of it.
fn state(runtime: &Runtime<App>) -> Option<(usize, Vec<String>)> {
    let main = runtime.state.main()?;
    Some((main.ask()?.index, main.answer()?.selected))
}

fn open_thread(runtime: &Runtime<App>) -> Option<String> {
    Some(runtime.state.main()?.thread_id()?.to_owned())
}

/// The menus, lists and dialogs that are open, and what floats over the window with the keyboard
/// in it. The sidebar's search results and a page's cards in the browser lie beside the
/// conversation: they count with the keyboard in them.
fn over(runtime: &Runtime<App>) -> Vec<String> {
    let shown: Vec<_> = { runtime.elements().into_iter() }
        .filter(|one| !one.exiting)
        .collect();
    let held = shown.iter().find(|one| one.focused);
    let holds = |path: &str| held.is_some_and(|one| one.path.starts_with(&format!("{path}/")));
    let floats = |path: &str| {
        let part = path.split('/').nth(1);
        !matches!(
            part,
            Some("main-column" | "sidebar" | "details-column" | "corner-buttons")
        )
    };
    let beside = [
        "/found",
        "/browser-sign-in",
        "/browser-files",
        "/browser-dialog",
    ];
    { shown.iter() }
        .filter(|one| {
            let layer = matches!(one.role, "menu" | "listbox" | "dialog" | "alertdialog");
            // A card that comes up under the pointer covers nothing either.
            let hovers = one.path.ends_with("-card-card");
            let beside = hovers || beside.iter().any(|end| one.path.ends_with(end));
            let covers = !beside || holds(&one.path);
            layer && covers || one.focused && floats(&one.path)
        })
        .map(|one| one.path.clone())
        .collect()
}

/// A digit at once, after one Tab and after three: those that answered although something lay
/// over the conversation.
fn answered_under_it(runtime: &mut Runtime<App>) -> (Vec<String>, usize) {
    let mut wrong = Vec::new();
    let mut tried = 0;
    let (before, thread) = (state(runtime), open_thread(runtime));
    for (tabs, more, typed) in [(0, 0, "1"), (1, 1, "1"), (3, 2, "2")] {
        for _ in 0..more {
            press(runtime, Key::Tab);
            still::forget();
        }
        let open = over(runtime);
        if open.is_empty() {
            continue;
        }
        tried += 1;
        digit(runtime, typed);
        still::forget();
        // Any key without Ctrl leaves the list of recent threads for the thread it is at.
        if open_thread(runtime) != thread {
            break;
        }
        if state(runtime) != before {
            wrong.push(format!("{typed} after {tabs} Tab under {open:?}"));
            break;
        }
    }
    (wrong, tried)
}

fn sweep(screen: &str, taken: &Mutex<BTreeSet<String>>) -> (BTreeSet<String>, usize, bool) {
    let open = || {
        still::forget();
        let mut runtime = scene_in(screen, SIZE, || scenes::NOW);
        still::forget();
        let asks = ask(&mut runtime);
        still::forget();
        asks.then_some(runtime)
    };
    let mut wrong = BTreeSet::new();
    let mut tried = 0;
    let Some(mut first) = open() else {
        return (wrong, tried, false);
    };
    let all = controls(&first);
    let bare = over(&first).is_empty();
    let answers = if bare {
        first.update(|_, tx| tx.blur());
        settle(&mut first);
        let before = state(&first);
        digit(&mut first, "1");
        state(&first) != before
    } else {
        let (found, count) = answered_under_it(&mut first);
        wrong.extend(found.into_iter().map(|one| format!("{screen}: {one}")));
        tried += count;
        false
    };
    for control in all.iter().filter(|one| !one.disabled) {
        let kind = name(control).replace(|one: char| one.is_ascii_digit(), "");
        if !taken.lock().expect("no sweep fails with it").insert(kind) {
            continue;
        }
        let Some(mut runtime) = open() else { continue };
        if runtime.try_click(&control.path).is_err() {
            continue;
        }
        settle(&mut runtime);
        still::forget();
        // The press itself may have answered, or gone to another thread.
        if state(&runtime).is_none() || over(&runtime).is_empty() {
            continue;
        }
        let (found, count) = answered_under_it(&mut runtime);
        let found = found.into_iter();
        wrong.extend(found.map(|one| format!("{screen}: {}: {one}", name(control))));
        tried += count;
    }
    (wrong, tried, answers)
}

#[test]
fn a_digit_answers_no_question_under_a_menu_or_a_dialog() {
    let taken = &Mutex::new(BTreeSet::new());
    let next = &AtomicUsize::new(0);
    let screens: Vec<_> = { scenes::ALL.iter() }
        .map(|(screen, _)| *screen)
        .filter(|screen| !screen.ends_with("dark") && !is_long(screen))
        .collect();
    let workers = std::thread::available_parallelism().map_or(2, |all| all.get().min(4));
    let found: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..workers)
            .map(|_| {
                let work = || {
                    let mut found = (BTreeSet::new(), 0, 0);
                    while let Some(screen) = screens.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let (wrong, tried, answers) = sweep(screen, taken);
                        found.0.extend(wrong);
                        found.1 += tried;
                        found.2 += usize::from(answers);
                    }
                    found
                };
                let thread = std::thread::Builder::new().stack_size(STACK);
                thread.spawn_scoped(scope, work).expect("a thread")
            })
            .collect();
        { threads.into_iter() }
            .map(|thread| thread.join().expect("a sweep"))
            .collect()
    });
    let tried: usize = found.iter().map(|(_, tried, _)| tried).sum();
    let answers: usize = found.iter().map(|(_, _, answers)| answers).sum();
    let wrong: BTreeSet<_> = found.into_iter().flat_map(|(wrong, ..)| wrong).collect();
    println!("{tried} digits under something; in {answers} scenes 1 answers with nothing open");
    assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
    assert!(tried > 200, "{tried}");
    assert!(answers > 20, "{answers}");
}

/// Presses 1 at once and after a Tab, which answers nothing, then once more with everything
/// closed and nothing holding the keyboard, which answers.
fn answers_only_when_closed(runtime: &mut Runtime<App>, what: &str) {
    let before = state(runtime);
    assert!(before.is_some(), "{what}: a question waits");
    assert!(!over(runtime).is_empty(), "{what}: it is open");
    let (wrong, tried) = answered_under_it(runtime);
    assert!(wrong.is_empty(), "{what}: {wrong:?}");
    assert_eq!(tried, 3, "{what}");
    for _ in 0..4 {
        if over(runtime).is_empty() {
            break;
        }
        press(runtime, Key::Escape);
    }
    assert_eq!(over(runtime), Vec::<String>::new(), "{what}: it is closed");
    runtime.update(|_, tx| tx.blur());
    settle(runtime);
    digit(runtime, "1");
    assert_ne!(
        state(runtime),
        before,
        "{what}: with nothing open it answers"
    );
}

/// Finding 415, as it was pressed by hand.
#[test]
fn a_digit_on_a_star_of_the_model_menu_answers_nothing() {
    let mut runtime = scene("question");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        main.open_menu(talia_native::field::Menu::Model);
    });
    settle(&mut runtime);
    answers_only_when_closed(&mut runtime, "the model menu");
}

/// The settings of a project, whose page lies over the whole window.
#[test]
fn a_digit_in_the_settings_of_a_project_answers_nothing() {
    let mut runtime = scene("question");
    main_mut(&mut runtime).set_up_project("p1");
    settle(&mut runtime);
    answers_only_when_closed(&mut runtime, "the settings");
}

/// What lies beside the conversation for as long as one likes takes no digit from the question, nor
/// does a card that came up under the pointer (row 432).
#[test]
fn a_digit_beside_search_results_a_pages_sign_in_or_a_hover_card_answers() {
    for (screen, part) in [
        ("search", "found"),
        ("browser-sign-in", "browser-sign-in"),
        ("issue-hover", "issue-card-card"),
    ] {
        let mut runtime = scene(screen);
        ask(&mut runtime);
        // The browser has a pane of its own.
        let state = |runtime: &Runtime<App>| {
            crate::beside::talk(runtime, |main| {
                Some((main.ask()?.index, main.answer()?.selected))
            })
        };
        assert!(state(&runtime).is_some(), "{screen}: a question waits");
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("a screen");
            main.focus_pane(main.talk_pane());
            tx.blur();
        });
        settle(&mut runtime);
        assert!(runtime.find(part).is_some(), "{screen}: it is shown");
        let before = state(&runtime);
        digit(&mut runtime, "1");
        assert_ne!(state(&runtime), before, "{screen}");
    }
}

/// The menu of another thread's row, and the question before that thread is deleted.
#[test]
fn a_digit_beside_another_threads_menu_and_delete_question_answers_nothing() {
    for asks in [false, true] {
        let mut runtime = scene("question");
        let open = open_thread(&runtime);
        let drawn = runtime.elements().into_iter().find_map(|one| {
            let row = one.path.strip_suffix("/card")?.rsplit('/').next()?;
            (Some(row) != open.as_deref()).then(|| row.to_owned())
        });
        let other = drawn.expect("another thread's row");
        right_click(&mut runtime, &other);
        if asks {
            choose(&mut runtime, "Delete…");
        }
        let what = if asks { "the question" } else { "the menu" };
        answers_only_when_closed(&mut runtime, what);
        assert_eq!(open_thread(&runtime), open);
    }
}

/// A digit is for the pane with the keyboard, wherever Tab has taken it.
#[test]
fn a_digit_in_one_pane_answers_no_question_of_the_other() {
    let mut runtime = scene("beside-streaming");
    let (left, right) = both(&runtime);
    assert!(ask(&mut runtime), "a question waits on the left");
    let asked = |runtime: &mut Runtime<App>| {
        let main = main_mut(runtime);
        let state = main.in_pane(left, |main| {
            Some((main.ask()?.index, main.answer()?.selected))
        });
        state.flatten().expect("the question")
    };
    let before = asked(&mut runtime);
    let mut there = 0;
    for _ in 0..80 {
        press(&mut runtime, Key::Tab);
        let place = main_of(&runtime).pane_ref(right).expect("a pane").place();
        let inside = format!("/pane:{place}/");
        let mut shown = runtime.elements().into_iter();
        if !shown.any(|one| one.focused && one.path.contains(&inside)) {
            continue;
        }
        there += 1;
        digit(&mut runtime, "1");
        assert_eq!(asked(&mut runtime), before);
    }
    assert!(there > 3, "Tab was {there} times in the other pane");
    runtime.update(|app, tx| {
        app.main_mut().expect("a screen").focus_pane(left);
        tx.blur();
    });
    settle(&mut runtime);
    digit(&mut runtime, "1");
    assert_ne!(asked(&mut runtime), before, "in its own pane it answers");
}

/// The docked details card and its button are part of the window, not a layer over it: with the
/// keyboard on them a digit still answers.
#[test]
fn a_digit_with_the_keyboard_in_the_docked_details_card_answers() {
    for part in ["/details-column/", "/details-toggle"] {
        let mut runtime = scene("question");
        let before = state(&runtime);
        let held = |runtime: &Runtime<App>| {
            let mut shown = runtime.elements().into_iter();
            shown.any(|one| one.focused && one.path.contains(part))
        };
        for _ in 0..200 {
            if held(&runtime) {
                break;
            }
            press(&mut runtime, Key::Tab);
        }
        assert!(held(&runtime), "Tab comes to {part}");
        assert_eq!(state(&runtime), before);
        digit(&mut runtime, "1");
        assert_ne!(state(&runtime), before, "{part}");
    }
}
