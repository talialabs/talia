//! Escape closes what lies on top, and stops the running turn only when nothing does
//! (`useChatShortcuts.ts`, `ESCAPE_LAYER_SELECTOR`).

use std::collections::BTreeSet;

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native::{SIZE, scenes};

use crate::walk::{controls, name};
use crate::window::stops_of;
use crate::{scene_in, settle};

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
    let main = runtime.state.main().expect("a screen");
    main.thread_id()
        .map_or(0, |thread| stops_of(runtime, thread).len())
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
