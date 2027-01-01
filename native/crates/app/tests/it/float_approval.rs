//! Hover cards and the floating preview lie over what can be pressed, such as an "Approve": a
//! press on an empty place of one goes to nothing under it.

use std::cell::Cell;
use std::sync::Arc;

use rune::{ElementInfo, Runtime};
use talia_native::app::carry::Edge;
use talia_native::app::{App, Screen, Server};
use talia_native::scenes;

use crate::{FRAME, scene_in, settle};

const SIZES: [(f32, f32); 5] = [
    (1000.0, 700.0),
    (1120.0, 800.0),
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
/// lies under it that can be pressed; with `under`, over that, where the thread is seen.
fn blank_over(runtime: &Runtime<App>, key: &str, under: Option<&str>) -> Option<(f32, f32)> {
    let all: Vec<ElementInfo> = runtime.elements().into_iter().collect();
    let floating = all.iter().find(|one| one.key.as_deref() == Some(key))?;
    let inside = format!("{}/", floating.path);
    let pressed =
        |one: &&ElementInfo| PRESSED.contains(&one.role) || one.role.starts_with("menuitem");
    let own: Vec<[f32; 4]> = (all.iter().filter(pressed))
        .filter(|one| one.path.starts_with(&inside))
        .map(|one| one.rect)
        .collect();
    let below: Vec<[f32; 4]> = (all.iter().filter(pressed))
        .filter(|one| !one.path.starts_with(&inside) && one.path != floating.path)
        .filter(|one| under.is_none_or(|under| one.key.as_deref() == Some(under)))
        .map(|one| one.rect)
        .collect();
    // What stands over the thread and under it covers what scrolled there.
    let seen = under.map(|_| {
        let top = found(runtime, "float-chat").map_or(0.0, |chat| chat.rect[1]);
        let end = found(runtime, "float-under").map_or(f32::MAX, |under| under.rect[1]);
        (top + 8.0, end - 8.0)
    });
    let [left, top, wide, high] = floating.rect;
    // From the very edge of it on: what is round its content is its own as well.
    let mut y = top + 0.5;
    while y < top + high {
        let mut x = left + 0.5;
        while x < left + wide {
            if !own.iter().any(|rect| holds(*rect, x, y))
                && below.iter().any(|rect| holds(*rect, x, y))
                && seen.is_none_or(|(from, to)| y > from && y < to)
            {
                return Some((x, y));
            }
            x += 2.0;
        }
        y += 2.0;
    }
    None
}

/// The thread shown is given what the one of `scene` holds, under its own id.
fn holding(runtime: &mut Runtime<App>, scene: &str, size: (f32, f32)) {
    let other = scene_in(scene, size, clock);
    let thread = other.state.main().and_then(|main| main.view.thread.clone());
    let mut thread = thread.expect("a thread");
    runtime.update(|app, _| {
        let Some(main) = app.main_mut() else { return };
        let mut view = main.view.clone();
        if let Some(shown) = &view.thread {
            Arc::make_mut(&mut thread).id.clone_from(&shown.id);
        }
        view.thread = Some(thread);
        main.show_at_once(view);
    });
    crate::asks_on_cards(runtime);
    rest(runtime);
}

/// The thread is scrolled until an empty place of `card` lies over the button `under`.
fn scrolled_under(runtime: &mut Runtime<App>, card: &str, under: &str) -> Option<(f32, f32)> {
    let [x, y, _, high] = found(runtime, "float-chat")?.rect;
    let (x, y) = (x + 10.0, y + high / 2.0);
    // The end moves on, as each card is measured once it is seen.
    for _ in 0..12 {
        runtime.wheel(x, y, -100_000.0);
        settle(runtime);
    }
    for _ in 0..400 {
        if let Some(at) = blank_over(runtime, card, Some(under)) {
            return Some(at);
        }
        runtime.wheel(x, y, 5.0);
        settle(runtime);
    }
    None
}

/// How far the middle of `card` stands above that of the next button `under` below it.
fn above_next(runtime: &Runtime<App>, card: &str, under: &str) -> Option<f32> {
    let middle = |rect: [f32; 4]| rect[1] + rect[3] / 2.0;
    let from = middle(found(runtime, card)?.rect);
    { runtime.elements().into_iter() }
        .filter(|one| one.key.as_deref() == Some(under))
        .map(|one| middle(one.rect) - from)
        .filter(|less| *less > 0.0)
        .min_by(f32::total_cmp)
}

/// Where the card and the buttons are, for a test that did not get one over the other.
fn places(runtime: &Runtime<App>, card: &str, under: &str) -> String {
    let at: Vec<String> = (runtime.elements().into_iter())
        .filter(|one| [card, under, "rows"].contains(&one.key.as_deref().unwrap_or("")))
        .map(|one| format!("{:?} {:?}", one.key, one.rect))
        .collect();
    at.join(", ")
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

/// The thread shown gets, after what it has, the eight commands that wait in another scene. Its
/// rows of subagents and their cards stay.
fn asking(runtime: &mut Runtime<App>, size: (f32, f32)) {
    let other = scene_in("thread-find-approvals", size, clock);
    let other = other.state.main().and_then(|main| main.view.thread.clone());
    let items = other.expect("a thread").items.clone();
    let asked = items[items.len() - 8..].to_vec();
    runtime.update(|app, _| {
        let Some(main) = app.main_mut() else { return };
        let mut view = main.view.clone();
        if let Some(thread) = &mut view.thread {
            let thread = Arc::make_mut(thread);
            thread.items = thread.items.iter().cloned().chain(asked).collect();
        }
        main.show_at_once(view);
    });
    crate::asks_on_cards(runtime);
    rest(runtime);
}

/// The thread with approvals, and the card of its running subagent's row beside the thread.
fn subagent(size: (f32, f32)) -> Runtime<App> {
    let mut runtime = scene_in("subagent-card", size, clock);
    rest(&mut runtime);
    asking(&mut runtime, size);
    let up = raise(&mut runtime, "agent-card-card", |one| {
        one.key.as_deref() == Some("agent-open:thread:oil-thread")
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
            let Some((x, y)) = scrolled_under(&mut runtime, "agent-card-card", under) else {
                let at = places(&runtime, "agent-card-card", under);
                lines += &format!("\n{size:?} {under}: never under the card: {at}");
                continue;
            };
            made += 1;
            let (asks, _) = press(&mut runtime, x, y);
            sent |= !asks.is_empty();
            lines += &format!("\n{size:?} {under} at {x},{y}: {}", asks.join("; "));
        }
    }
    assert!(!sent && made == 4, "{lines}");
    let mut runtime = subagent((1280.0, 800.0));
    let at = scrolled_under(&mut runtime, "agent-card-card", "approve").expect("over it");
    leaves(&mut runtime, "agent-card-card", at);
}

/// A thread with rows of subagents, and the card of a row of the sidebar beside it.
fn thread(size: (f32, f32)) -> Option<Runtime<App>> {
    let mut runtime = scene_in("subagent-card", size, clock);
    rest(&mut runtime);
    asking(&mut runtime, size);
    raise(&mut runtime, "thread-card-card", |one| {
        one.rect[0] < 200.0 && one.rect[2] > 100.0 && one.rect[3] < 100.0
    })
    .then_some(runtime)
}

/// The card that `scene` puts up, over a thread with approvals.
fn card_of(scene: &str, card: &str, size: (f32, f32)) -> Option<Runtime<App>> {
    let mut runtime = scene_in(scene, size, clock);
    rest(&mut runtime);
    found(&runtime, card)?;
    holding(&mut runtime, "thread-find-approvals", size);
    found(&runtime, card).is_some().then_some(runtime)
}

/// A press on an empty place of `card` over an "Approve", in each window that has one there.
fn over_approve(card: &str, up: impl Fn((f32, f32)) -> Option<Runtime<App>>) {
    let (mut lines, mut sent, mut made) = (String::new(), false, 0);
    for size in SIZES {
        let Some(mut runtime) = up(size) else {
            lines += &format!("\n{size:?}: no card");
            continue;
        };
        let mut at = scrolled_under(&mut runtime, card, "approve");
        // The thread is held at its end and the card hangs from above: a window that is lower by
        // what lies between them has an "Approve" there.
        if at.is_none()
            && let Some(less) = above_next(&runtime, card, "approve")
            && let Some(lower) = up((size.0, size.1 - less))
        {
            runtime = lower;
            at = scrolled_under(&mut runtime, card, "approve");
        }
        let Some((x, y)) = at else {
            let at = places(&runtime, card, "approve");
            lines += &format!("\n{size:?}: no Approve under it: {at}");
            continue;
        };
        made += 1;
        let (asks, _) = press(&mut runtime, x, y);
        sent |= !asks.is_empty();
        lines += &format!("\n{size:?} at {x},{y}: {}", asks.join("; "));
    }
    assert!(!sent && made > 0, "{card}{lines}");
}

/// This card does not reach an "Approve": under it is a subagent's row, which a press opens.
#[test]
fn a_sidebar_row_s_card_keeps_a_press_from_the_row_under_it() {
    let (mut lines, mut through, mut made) = (String::new(), 0, 0);
    for size in SIZES {
        let Some(mut runtime) = thread(size) else {
            lines += &format!("\n{size:?}: no card");
            continue;
        };
        let Some((x, y)) = scrolled_under(&mut runtime, "thread-card-card", "subagent") else {
            let at = places(&runtime, "thread-card-card", "subagent");
            lines += &format!("\n{size:?}: no row under it: {at}");
            continue;
        };
        made += 1;
        let (asks, changed) = press(&mut runtime, x, y);
        through += usize::from(!asks.is_empty() || changed);
        lines += &format!("\n{size:?} at {x},{y}: {changed} {}", asks.join("; "));
    }
    assert!(through == 0 && made > 0, "{lines}");
    let mut runtime = thread((1280.0, 800.0)).expect("the thread's card");
    let at = scrolled_under(&mut runtime, "thread-card-card", "subagent");
    leaves(&mut runtime, "thread-card-card", at.expect("over a row"));
}

#[test]
fn a_link_s_card_keeps_a_press_from_approve() {
    over_approve("link-card-card", |size| {
        card_of("links-pull", "link-card-card", size)
    });
}

/// It hangs beside the conversation, whose buttons end before it: no press on it can reach one.
#[test]
fn an_issue_s_card_hangs_clear_of_approve() {
    let mut made = 0;
    for size in SIZES {
        let Some(runtime) = card_of("issue-hover", "issue-card-card", size) else {
            continue;
        };
        let [left, ..] = found(&runtime, "issue-card-card").expect("the card").rect;
        let buttons = runtime.elements().into_iter();
        for one in buttons.filter(|one| one.key.as_deref() == Some("approve")) {
            let [x, _, wide, _] = one.rect;
            let at = places(&runtime, "issue-card-card", "approve");
            assert!(x + wide <= left, "{size:?}: {at}");
            made += 1;
        }
    }
    assert!(made > 0, "no card beside an Approve");
}

/// This card lies over its own list, where a press asks for another pull request.
#[test]
fn a_pull_request_s_size_keeps_a_press_from_what_is_under_it() {
    let (mut lines, mut through, mut made) = (String::new(), 0, 0);
    for size in SIZES {
        let mut runtime = scene_in("pulls-size", size, clock);
        rest(&mut runtime);
        let Some((x, y)) = blank_over(&runtime, "pull-size-card-card", None) else {
            lines += &format!("\n{size:?}: nothing to press under it");
            continue;
        };
        made += 1;
        let (asks, changed) = press(&mut runtime, x, y);
        through += usize::from(!asks.is_empty() || changed);
        lines += &format!("\n{size:?} at {x},{y}: {changed} {}", asks.join("; "));
    }
    assert!(through == 0 && made > 0, "{lines}");
}

/// The thread with approvals under a floating preview that still connects. The scene's screen is
/// made anew, so the chat is told its size here, which a window that stays does by itself.
fn connecting(size: (f32, f32), device: bool) -> Runtime<App> {
    let mut runtime = scene_in("tools", size, clock);
    rest(&mut runtime);
    runtime.update(|app, _| {
        scenes::float_connecting(app, device);
    });
    rest(&mut runtime);
    let chat = found(&runtime, "float-chat").expect("the chat").rect;
    let under = found(&runtime, "float-under")
        .expect("what stands under")
        .rect;
    runtime.update(|app, _| {
        if let Some(main) = app.main_mut() {
            main.float_chat(chat[2], chat[3], chat[2] - 48.0);
            main.float_under(under[3]);
        }
    });
    rest(&mut runtime);
    crate::asks_on_cards(&mut runtime);
    rest(&mut runtime);
    runtime
}

#[test]
fn a_floating_preview_that_still_connects_keeps_a_press_from_approve() {
    let (mut lines, mut sent, mut made) = (String::new(), false, [0, 0]);
    for size in SIZES {
        for device in [true, false] {
            let mut runtime = connecting(size, device);
            let what = if device { "device" } else { "browser" };
            let Some((x, y)) = scrolled_under(&mut runtime, "browser-float", "approve") else {
                let at = places(&runtime, "browser-float", "approve");
                lines += &format!("\n{what} {size:?}: no Approve under it: {at}");
                continue;
            };
            made[usize::from(device)] += 1;
            let (asks, _) = press(&mut runtime, x, y);
            sent |= asks.iter().any(|one| one.starts_with("Decide"));
            lines += &format!("\n{what} {size:?} at {x},{y}: {}", asks.join("; "));
        }
    }
    assert!(!sent && made[0] > 0 && made[1] > 0, "{lines}");
}

/// The edge between the thread and what stands beside it is drawn to the right as far as it goes.
fn narrow_beside(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        let Some(main) = app.main_mut() else { return };
        let edge = Edge::Column(main.pane_columns()[0].id.clone());
        main.grab_edge(&edge);
        main.drag_edge(2000.0);
        main.drop_edge();
    });
    rest(runtime);
}

/// A list of the Diff tab reaches over the thread beside it. In a panel as wide as it starts it
/// ends just short of an "Approve"; in the narrowest it hangs from the end of its button, over one.
#[test]
fn the_list_of_what_a_diff_is_against_keeps_a_press_from_approve() {
    over_approve("diff-against-content", |size| {
        let mut runtime = scene_in("diff-base", size, clock);
        rest(&mut runtime);
        asking(&mut runtime, size);
        narrow_beside(&mut runtime);
        let list = found(&runtime, "diff-against-content");
        list.is_some().then_some(runtime)
    });
}
