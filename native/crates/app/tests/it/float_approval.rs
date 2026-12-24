//! Hover cards and the floating preview lie over what can be pressed, such as an "Approve": a
//! press on an empty place of one goes to nothing under it.

use std::cell::Cell;

use rune::{ElementInfo, Runtime};
use talia_native::app::{App, Screen, Server};
use talia_native::scenes;

use crate::{FRAME, scene_in, settle};

const SIZES: [(f32, f32); 4] = [
    (1000.0, 700.0),
    (1280.0, 800.0),
    (1440.0, 900.0),
    (1920.0, 1080.0),
];
const PRESSED: [&str; 6] = ["button", "textbox", "option", "checkbox", "switch", "link"];

thread_local! {
    static LATER: Cell<i64> = const { Cell::new(0) };
}

fn clock() -> i64 {
    scenes::NOW + LATER.with(Cell::get)
}

/// What was asked of the server.
fn asked(runtime: &Runtime<App>) -> Vec<String> {
    let actions = match &runtime.state.screen {
        Screen::Main(main) => match &main.server {
            Server::Scripted(actions) => actions.as_slice(),
            _ => &[],
        },
        Screen::Pairing(_) => &[],
    };
    actions.iter().map(|action| format!("{action:?}")).collect()
}

fn seen(runtime: &Runtime<App>) -> Vec<String> {
    (runtime.elements().into_iter())
        .map(|one| format!("{} {:?}", one.path, one.label))
        .collect()
}

fn rest(runtime: &mut Runtime<App>) {
    for _ in 0..60 {
        runtime.frame(FRAME);
    }
    settle(runtime);
}

fn holds([x, y, wide, high]: [f32; 4], px: f32, py: f32) -> bool {
    px >= x && px < x + wide && py >= y && py < y + high
}

fn found(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some(key))
}

/// A press at a place: what it asked of the server, and whether the screen is another.
fn press(runtime: &mut Runtime<App>, x: f32, y: f32) -> (Vec<String>, bool) {
    runtime.pointer_move(x, y);
    rest(runtime);
    let (before, shown) = (asked(runtime).len(), seen(runtime));
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    rest(runtime);
    (asked(runtime).split_off(before), seen(runtime) != shown)
}

/// A point of the floating thing `key` with nothing of its own to press, over something of what
/// lies under it that can be pressed; with `under`, over that.
fn blank_over(runtime: &Runtime<App>, key: &str, under: Option<&str>) -> Option<(f32, f32)> {
    let all: Vec<ElementInfo> = runtime.elements().into_iter().collect();
    let floating = all.iter().find(|one| one.key.as_deref() == Some(key))?;
    let inside = format!("{}/", floating.path);
    let pressed = |one: &&ElementInfo| PRESSED.contains(&one.role);
    let own: Vec<[f32; 4]> = (all.iter().filter(pressed))
        .filter(|one| one.path.starts_with(&inside))
        .map(|one| one.rect)
        .collect();
    let below: Vec<[f32; 4]> = (all.iter().filter(pressed))
        .filter(|one| !one.path.starts_with(&inside) && one.path != floating.path)
        .filter(|one| under.is_none_or(|under| one.key.as_deref() == Some(under)))
        .map(|one| one.rect)
        .collect();
    let [left, top, wide, high] = floating.rect;
    // The padding first: the very edge of the card.
    let mut y = top + 2.0;
    while y < top + high - 2.0 {
        let mut x = left + 2.0;
        while x < left + wide - 2.0 {
            if !own.iter().any(|rect| holds(*rect, x, y))
                && below.iter().any(|rect| holds(*rect, x, y))
            {
                return Some((x, y));
            }
            x += 3.0;
        }
        y += 3.0;
    }
    None
}

/// The pointer is rested on one thing after another that `of` picks until `card` is up.
fn raise(runtime: &mut Runtime<App>, card: &str, of: impl Fn(&ElementInfo) -> bool) -> bool {
    let places: Vec<[f32; 4]> = (runtime.elements().into_iter())
        .filter(|one| of(one))
        .map(|one| one.rect)
        .collect();
    for [x, y, wide, high] in places {
        runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
        rest(runtime);
        runtime.update(|app, _| {
            if let Some(main) = app.main_mut() {
                main.thread_card_tick(clock() + 10_000);
            }
        });
        rest(runtime);
        if found(runtime, card).is_some() {
            return true;
        }
    }
    false
}

/// The pointer goes from the card to the window's corner, and time passes.
fn leaves(runtime: &mut Runtime<App>, card: &str, at: (f32, f32)) {
    runtime.pointer_move(at.0, at.1);
    rest(runtime);
    runtime.pointer_move(1.0, 1.0);
    rest(runtime);
    LATER.with(|later| later.set(later.get() + 10_000));
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.thread_card_tick(clock());
        }
    });
    rest(runtime);
    assert!(found(runtime, card).is_none(), "{card} goes");
}

/// The thread with a subagent's row and approvals, and the card of that row over the thread.
fn subagent(size: (f32, f32)) -> Runtime<App> {
    let mut runtime = scene_in("subagent-approvals", size, clock);
    rest(&mut runtime);
    let up = raise(&mut runtime, "agent-card-card", |one| {
        one.label
            .as_deref()
            .is_some_and(|label| label.contains("Measure the oil"))
    });
    assert!(up, "the subagent's card at {size:?}");
    runtime
}

#[test]
fn a_subagent_s_card_keeps_a_press_from_approve_and_decline() {
    let (mut lines, mut sent, mut made) = (String::new(), false, 0);
    for size in [(1280.0, 800.0), (1440.0, 900.0)] {
        for under in ["approve", "decline"] {
            let mut runtime = subagent(size);
            let Some((x, y)) = blank_over(&runtime, "agent-card-card", Some(under)) else {
                lines += &format!("\n{size:?} {under}: never under the card");
                continue;
            };
            made += 1;
            let (asks, _) = press(&mut runtime, x, y);
            sent |= !asks.is_empty();
            lines += &format!("\n{size:?} {under} at {x},{y}: {}", asks.join("; "));
        }
    }
    println!("{lines}");
    assert!(!sent && made > 0, "{lines}");
    let mut runtime = subagent((1280.0, 800.0));
    let at = blank_over(&runtime, "agent-card-card", None).expect("over something");
    leaves(&mut runtime, "agent-card-card", at);
}

/// A press on an empty place of `card`, which `up` puts on the screen, in each window.
fn others(
    name: &str,
    card: &str,
    up: impl Fn((f32, f32)) -> Option<Runtime<App>>,
) -> (String, usize, usize) {
    let (mut lines, mut through, mut made) = (String::new(), 0, 0);
    for size in SIZES {
        let Some(mut runtime) = up(size) else {
            lines += &format!("\n{name} {size:?}: no card");
            continue;
        };
        let Some((x, y)) = blank_over(&runtime, card, None) else {
            lines += &format!("\n{name} {size:?}: nothing to press under it");
            continue;
        };
        made += 1;
        let (asks, changed) = press(&mut runtime, x, y);
        if !asks.is_empty() || changed {
            through += 1;
        }
        lines += &format!(
            "\n{name} {size:?} at {x},{y}: changed={changed} {}",
            asks.join("; ")
        );
    }
    (lines, through, made)
}

#[test]
fn the_other_hover_cards_keep_a_press_from_what_is_under_them() {
    let shown = |scene: &'static str, card: &'static str| {
        move |size| {
            let mut runtime = scene_in(scene, size, clock);
            rest(&mut runtime);
            found(&runtime, card).is_some().then_some(runtime)
        }
    };
    let thread = |size: (f32, f32)| {
        let mut runtime = scene_in("thread-find-approvals", size, clock);
        rest(&mut runtime);
        raise(&mut runtime, "thread-card-card", |one| {
            one.rect[0] < 200.0 && one.rect[2] > 100.0 && one.rect[3] < 100.0
        })
        .then_some(runtime)
    };
    let results = [
        others("thread", "thread-card-card", thread),
        others(
            "link",
            "link-card-card",
            shown("links-pull", "link-card-card"),
        ),
        others(
            "issue",
            "issue-card-card",
            shown("issue-hover", "issue-card-card"),
        ),
        others(
            "size",
            "pull-size-card-card",
            shown("pulls-size", "pull-size-card-card"),
        ),
    ];
    let lines: String = results.iter().map(|one| one.0.clone()).collect();
    println!("{lines}");
    let through: usize = results.iter().map(|one| one.1).sum();
    let made: usize = results.iter().map(|one| one.2).sum();
    assert!(through == 0 && made > 0, "{lines}");
    let mut runtime = thread((1280.0, 800.0)).expect("the thread's card");
    let at = blank_over(&runtime, "thread-card-card", None).expect("over something");
    leaves(&mut runtime, "thread-card-card", at);
}

#[test]
fn a_floating_preview_that_still_connects_keeps_a_press_from_approve() {
    let (mut lines, mut sent, mut made) = (String::new(), false, 0);
    for size in SIZES {
        for device in [true, false] {
            let mut runtime = scene_in("thread-find-approvals", size, clock);
            settle(&mut runtime);
            runtime.update(|app, _| scenes::float_connecting(app, device));
            rest(&mut runtime);
            for _ in 0..3 {
                runtime.wheel(size.0 / 3.0, size.1 / 2.0, -100_000.0);
                settle(&mut runtime);
            }
            let what = if device { "device" } else { "browser" };
            let mut at = None;
            for _ in 0..300 {
                at = blank_over(&runtime, "browser-float", Some("approve"));
                if at.is_some() {
                    break;
                }
                runtime.wheel(size.0 / 3.0, size.1 / 2.0, 6.0);
                settle(&mut runtime);
            }
            let Some((x, y)) = at else {
                let up = found(&runtime, "browser-float").is_some();
                lines += &format!("\n{what} {size:?}: no Approve under it (up={up})");
                continue;
            };
            made += 1;
            let (asks, _) = press(&mut runtime, x, y);
            sent |= asks.iter().any(|one| one.starts_with("Decide"));
            lines += &format!("\n{what} {size:?} at {x},{y}: {}", asks.join("; "));
        }
    }
    println!("{lines}");
    assert!(!sent && made > 0, "{lines}");
}
