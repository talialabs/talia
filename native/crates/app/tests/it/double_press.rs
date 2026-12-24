//! The second of two quick presses of the pointer at one place, where the first closed a list, sent
//! or approved something: it approves, declines, sends and stops nothing (row 459).

use rune::Runtime;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::Action;
use talia_native_client::background;

use crate::no_second_approve::{another, beside};
use crate::window::{actions, main_of};
use crate::{FRAME, enter_text, scene, scene_in, settle};

fn wait(runtime: &mut Runtime<App>, seconds: f64) {
    let mut left = seconds;
    while left > 0.0 {
        runtime.frame(FRAME);
        left -= FRAME;
    }
}

/// Down and up as a hand does it.
fn press(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

/// Where the elements with this key are, in the order they are drawn.
fn places(runtime: &Runtime<App>, key: &str) -> Vec<[f32; 4]> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.key.as_deref() == Some(key) && !one.exiting)
        .map(|one| one.rect)
        .collect()
}

fn middle([x, y, width, height]: [f32; 4]) -> [f32; 2] {
    [x + width / 2.0, y + height / 2.0]
}

fn has([x, y, width, height]: [f32; 4], [at, down]: [f32; 2]) -> bool {
    (x..=x + width).contains(&at) && (y..=y + height).contains(&down)
}

/// What was approved, declined, sent or stopped.
fn done(runtime: &Runtime<App>) -> Vec<String> {
    let done = actions(runtime).iter().filter_map(|one| match one {
        Action::Decide { request, .. } => Some(format!("decided {request}")),
        Action::Send { .. } => Some("sent".to_owned()),
        Action::Stop { .. } => Some("stopped".to_owned()),
        Action::Call { call, .. } if call.payload["type"] == background::stop("")["type"] => {
            Some("stopped".to_owned())
        }
        _ => None,
    });
    done.collect()
}

/// The middle of what two elements share.
fn shared(one: [f32; 4], other: [f32; 4]) -> Option<[f32; 2]> {
    let along = |at: usize| {
        let from = one[at].max(other[at]);
        let to = (one[at] + one[at + 2]).min(other[at] + other[at + 2]);
        (to - from > 4.0).then_some(f32::midpoint(from, to))
    };
    Some([along(0)?, along(1)?])
}

/// The list opens inside the message field and lifts the card above it. Where Approve comes to
/// rest under the pointer when a row closes the list, a second press goes to it.
#[test]
fn a_double_press_on_a_row_of_a_list_approves_nothing() {
    let (mut under, mut wrong) = (0, Vec::new());
    for size in [
        (1360.0, 430.0),
        (1000.0, 430.0),
        (760.0, 430.0),
        (640.0, 860.0),
    ] {
        for list in ["effort", "access"] {
            for button in ["approve", "decline", "session"] {
                let mut runtime = scene_in("approval", size, || scenes::NOW);
                let Some(rest) = places(&runtime, button).first().copied() else {
                    continue;
                };
                if runtime.try_click(list).is_err() {
                    continue;
                }
                settle(&mut runtime);
                let all = runtime.elements().into_iter();
                let mut rows = all.filter(|one| {
                    let key = one.key.as_deref();
                    !one.exiting && key.is_some_and(|key| key.starts_with("option:"))
                });
                let Some(at) = rows.find_map(|row| shared(row.rect, rest)) else {
                    continue;
                };
                press(&mut runtime, at);
                wait(&mut runtime, 0.3);
                let there = places(&runtime, button);
                under += usize::from(there.iter().any(|rect| has(*rect, at)));
                press(&mut runtime, at);
                settle(&mut runtime);
                if !done(&runtime).is_empty() || runtime.find("always-on").is_some() {
                    wrong.push(format!("{size:?}, {list}, {button}: {:?}", done(&runtime)));
                }
            }
        }
    }
    assert!(
        under > 0,
        "no button came under the pointer: the test tries nothing"
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The list of commands is a dialog, behind which the window itself hears no press.
#[test]
fn a_double_press_on_a_row_of_the_palette_approves_nothing() {
    for button in ["approve", "decline", "session"] {
        let mut runtime = scene("approval");
        let at = middle(places(&runtime, button)[0]);
        runtime.update(|app, _| {
            app.main_mut().expect("a screen").open_palette(scenes::NOW);
        });
        settle(&mut runtime);
        // A press beside the list closes it.
        press(&mut runtime, at);
        assert!(
            main_of(&runtime).palette().is_none(),
            "{button}: it is closed"
        );
        wait(&mut runtime, 0.2);
        press(&mut runtime, at);
        settle(&mut runtime);
        assert!(done(&runtime).is_empty(), "{button}: {:?}", done(&runtime));
        assert!(runtime.find("always-on").is_none(), "{button}");
    }
}

#[test]
fn a_double_press_on_one_approval_answers_no_other() {
    for button in ["approve", "decline"] {
        for card in [0, 1] {
            for pause in [0.05, 0.3, 0.45] {
                let mut runtime = beside(another);
                let at = middle(places(&runtime, button)[card]);
                press(&mut runtime, at);
                assert_eq!(done(&runtime).len(), 1, "the first press answers");
                wait(&mut runtime, pause);
                press(&mut runtime, at);
                settle(&mut runtime);
                let done = done(&runtime);
                assert_eq!(done.len(), 1, "{button} {card} {pause}: {done:?}");
            }
        }
    }
}

/// While the agent works, Send is where Stop is as soon as the field is empty.
#[test]
fn a_double_press_on_send_does_not_stop_the_turn() {
    let mut runtime = scene("queue");
    assert!(main_of(&runtime).is_running());
    runtime.click("message");
    enter_text(&mut runtime, "Only the oldest ones.");
    settle(&mut runtime);
    let at = middle(places(&runtime, "send")[0]);
    press(&mut runtime, at);
    assert_eq!(done(&runtime), ["sent"]);
    wait(&mut runtime, 0.3);
    assert!(
        has(places(&runtime, "stop")[0], at),
        "Stop is under the pointer"
    );
    press(&mut runtime, at);
    assert_eq!(done(&runtime), ["sent"]);
    // A press later is one of its own.
    wait(&mut runtime, 0.8);
    press(&mut runtime, at);
    assert_eq!(done(&runtime), ["sent", "stopped"]);
}

/// Two quick presses at two places are two presses.
#[test]
fn a_quick_press_elsewhere_counts() {
    let mut runtime = scene("approval");
    let [decline, approve] = ["decline", "approve"].map(|key| middle(places(&runtime, key)[0]));
    let beside = [decline[0], decline[1] - 40.0];
    press(&mut runtime, beside);
    press(&mut runtime, approve);
    assert_eq!(done(&runtime).len(), 1, "{:?}", done(&runtime));
}
