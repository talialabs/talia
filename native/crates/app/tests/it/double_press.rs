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

/// The list opens inside the message field and lifts the card above it. While a row closes it the
/// card glides back, and its buttons pass under the pointer: a second press goes to one of them.
#[test]
fn a_double_press_on_a_row_of_a_list_approves_nothing() {
    let (mut tried, mut wrong) = (0, Vec::new());
    let open = |size, list: &str| {
        let mut runtime = scene_in("approval", size, || scenes::NOW);
        let columns: Vec<_> = { ["approve", "decline", "session"].into_iter() }
            .filter_map(|button| {
                places(&runtime, button)
                    .first()
                    .map(|rect| middle(*rect)[0])
            })
            .collect();
        runtime.click(list);
        settle(&mut runtime);
        let all = runtime.elements().into_iter();
        let rows: Vec<_> = all
            .filter(|one| {
                let key = one.key.as_deref();
                !one.exiting && key.is_some_and(|key| key.starts_with("option:"))
            })
            .map(|one| one.rect)
            .collect();
        (runtime, columns, rows)
    };
    for size in [(1360.0, 430.0), (1360.0, 860.0)] {
        for list in ["effort", "access"] {
            let (_, columns, rows) = open(size, list);
            for (row, x) in rows
                .iter()
                .flat_map(|row| columns.iter().map(move |x| (row, *x)))
            {
                let at = [x, middle(*row)[1]];
                if !has(*row, at) {
                    continue;
                }
                for pause in [0.1, 0.2, 0.3, 0.4, 0.5] {
                    let (mut runtime, ..) = open(size, list);
                    press(&mut runtime, at);
                    wait(&mut runtime, pause);
                    press(&mut runtime, at);
                    settle(&mut runtime);
                    tried += 1;
                    if !done(&runtime).is_empty() || runtime.find("always-on").is_some() {
                        let done = done(&runtime);
                        wrong.push(format!("{size:?}, {list}, {at:?}, {pause} s: {done:?}"));
                    }
                }
            }
        }
    }
    println!("{tried} double presses");
    assert!(tried > 50, "{tried}");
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
