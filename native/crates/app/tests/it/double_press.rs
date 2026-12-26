//! The second of two quick presses of the pointer at one place, where the first closed a list, sent
//! or approved something: it approves, declines, sends and stops nothing (row 459).

use std::sync::Arc;

use rune::Runtime;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::Action;
use talia_native_client::background;
use talia_native_client::thread::{Item, Kind, ThreadView};

use crate::no_second_approve::{another, beside};
use crate::window::{actions, main_of};
use crate::{FRAME, enter_text, scene, scene_in, settle, stands};

type Scene = fn() -> Runtime<App>;

pub(crate) fn wait(runtime: &mut Runtime<App>, seconds: f64) {
    let mut left = seconds;
    while left > 0.0 {
        crate::later(FRAME);
        runtime.frame(FRAME);
        left -= FRAME;
    }
}

/// The time that the guards against a wrong press go by.
pub(crate) fn now(runtime: &mut Runtime<App>) -> f64 {
    let mut now = 0.0;
    runtime.update(|_, tx| now = tx.clock());
    now
}

/// Waits until that time is `then`, also where coming to rest took some of it: the colour of a
/// button eases under the pointer.
pub(crate) fn wait_until(runtime: &mut Runtime<App>, then: f64) {
    let left = then - now(runtime);
    wait(runtime, left);
}

/// Down and up as a hand does it.
pub(crate) fn press(runtime: &mut Runtime<App>, [x, y]: [f32; 2]) {
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

/// Where the elements with this key are, in the order they are drawn.
pub(crate) fn places(runtime: &Runtime<App>, key: &str) -> Vec<[f32; 4]> {
    let all = runtime.elements().into_iter();
    all.filter(|one| one.key.as_deref() == Some(key) && !one.exiting)
        .map(|one| one.rect)
        .collect()
}

pub(crate) fn middle([x, y, width, height]: [f32; 4]) -> [f32; 2] {
    [x + width / 2.0, y + height / 2.0]
}

pub(crate) fn has([x, y, width, height]: [f32; 4], [at, down]: [f32; 2]) -> bool {
    (x..=x + width).contains(&at) && (y..=y + height).contains(&down)
}

/// What was approved, declined, sent or stopped.
pub(crate) fn done(runtime: &Runtime<App>) -> Vec<String> {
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

/// A list of the message field lies over what asks there, and closes with the first press.
#[test]
fn a_double_press_on_a_row_of_a_list_approves_nothing() {
    let (mut tried, mut wrong) = (0, Vec::new());
    let open = |size, list: &str| {
        let mut runtime = scene_in("approval", size, || scenes::NOW);
        stands(&mut runtime);
        runtime.click(list);
        settle(&mut runtime);
        let all = runtime.elements().into_iter();
        let rows: Vec<_> = all
            .filter(|one| {
                let key = one.key.as_deref();
                let row = |key: &str| key.starts_with("option:") || key.starts_with("access:");
                !one.exiting && key.is_some_and(row)
            })
            .map(|one| one.rect)
            .collect();
        (runtime, rows)
    };
    for size in [(1360.0, 430.0), (1360.0, 860.0)] {
        for list in ["effort", "access"] {
            let (_, rows) = open(size, list);
            let ends = |row: &[f32; 4]| [0.1, 0.9].map(|part| row[0] + row[2] * part);
            for (row, x) in { rows.iter() }.flat_map(|row| ends(row).map(|x| (row, x))) {
                let at = [x, middle(*row)[1]];
                for pause in [0.1, 0.3, 0.5] {
                    let (mut runtime, _) = open(size, list);
                    press(&mut runtime, at);
                    wait(&mut runtime, pause);
                    press(&mut runtime, at);
                    settle(&mut runtime);
                    tried += 1;
                    if !done(&runtime).is_empty() {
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

/// The same list over what waits to be sent, over a question that can be skipped and over a run
/// that failed.
#[test]
fn a_double_press_on_a_row_of_a_list_takes_nothing_from_the_queue_and_answers_nothing() {
    let question = || {
        let mut runtime = scene("question");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a screen");
            let mut view = main.view.clone();
            let thread = view.thread.as_deref().cloned().expect("a thread");
            let mut items: Vec<Arc<Item>> = thread.items.to_vec();
            for item in &mut items {
                if let Kind::Question(asked) = &mut Arc::make_mut(item).kind
                    && asked.waiting.pending
                {
                    asked.message = true;
                    asked.questions.truncate(1);
                    asked.questions[0].multi_select = Some(true);
                }
            }
            let items = items.into();
            view.thread = Some(Arc::new(ThreadView { items, ..thread }));
            main.show_at_once(view);
        });
        stands(&mut runtime);
        runtime
    };
    let queue = || scene("queue");
    // With no row of its own for the error, "Retry" stands over the field, where lists close.
    let failed = || {
        let mut runtime = scene("run-failed");
        runtime.update(|app, _| {
            let main = app.main_mut().expect("a screen");
            let mut view = main.view.clone();
            let thread = view.thread.as_deref().cloned().expect("a thread");
            let items = thread.items.iter().filter(|item| item.id != "error");
            let items = items.cloned().collect::<Vec<_>>().into();
            view.thread = Some(Arc::new(ThreadView { items, ..thread }));
            main.show_at_once(view);
        });
        settle(&mut runtime);
        runtime
    };
    let ways: [(Scene, &[&str]); 3] = [
        (
            queue,
            &["send-queued", "remove-queued", "move-up", "move-down"],
        ),
        (question, &["dismiss", "answer"]),
        // A run that failed is sent again by one press.
        (failed, &["retry"]),
    ];
    let said = |runtime: &Runtime<App>| {
        let main = main_of(runtime);
        let ask = main.ask().map(|ask| (ask.index, ask.responding));
        let chosen = main.answer().map(|answer| answer.selected);
        format!("{ask:?} {chosen:?} {}", actions(runtime).len())
    };
    for (make, buttons) in ways {
        let (mut tried, mut wrong) = (0, Vec::new());
        let runtime = make();
        let columns: Vec<_> = { buttons.iter() }
            .flat_map(|button| places(&runtime, button))
            .map(|rect| middle(rect)[0])
            .collect();
        assert!(!columns.is_empty(), "{buttons:?} are shown");
        for list in ["effort", "access"] {
            let mut open = make();
            open.click(list);
            settle(&mut open);
            let [x, y, width, height] = places(&open, "menu")[0];
            // What lies under the list, whatever its rows are, and the buttons' own columns.
            let across = { (0..8).map(|part| x + width * (part as f32 + 0.5) / 8.0) }
                .chain(columns.iter().copied())
                .filter(|at| (x..=x + width).contains(at));
            for x in across {
                for down in 0..(height / 14.0) as usize {
                    let at = [x, y + 8.0 + down as f32 * 14.0];
                    let mut runtime = make();
                    runtime.click(list);
                    settle(&mut runtime);
                    press(&mut runtime, at);
                    if main_of(&runtime).menu().is_some() {
                        continue;
                    }
                    wait(&mut runtime, 0.3);
                    let before = said(&runtime);
                    press(&mut runtime, at);
                    settle(&mut runtime);
                    tried += 1;
                    let after = said(&runtime);
                    if before != after {
                        let last = actions(&runtime).last();
                        wrong.push(format!("{list}, {at:?}: {before} -> {after}, {last:?}"));
                    }
                }
            }
        }
        println!("{buttons:?}: {tried} double presses");
        assert!(tried > 20, "{buttons:?}: {tried}");
        assert!(wrong.is_empty(), "{buttons:?}: {wrong:#?}");
    }
}

/// The next message of the queue comes up to where the one was that is sent, taken away or moved
/// down: moved down as well, it would undo the first press.
#[test]
fn a_double_press_in_the_queue_is_for_one_message() {
    for button in ["send-queued", "remove-queued", "move-down"] {
        let mut runtime = scene("queue");
        let had = actions(&runtime).len();
        let at = middle(places(&runtime, button)[0]);
        press(&mut runtime, at);
        assert_eq!(actions(&runtime).len(), had + 1, "{button}");
        wait(&mut runtime, 0.3);
        press(&mut runtime, at);
        settle(&mut runtime);
        assert_eq!(actions(&runtime).len(), had + 1, "{button}, pressed again");
    }
}

/// The list of commands is a dialog, behind which the window itself hears no press.
#[test]
fn a_double_press_on_a_row_of_the_palette_approves_nothing() {
    for button in ["approve", "decline"] {
        let mut runtime = scene("approval");
        stands(&mut runtime);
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
    }
}

#[test]
fn a_double_press_on_one_approval_answers_no_other() {
    for button in ["approve", "decline"] {
        for pause in [0.05, 0.3, 0.45, 2.0] {
            let mut runtime = beside(another);
            stands(&mut runtime);
            assert_eq!(places(&runtime, button).len(), 1, "one is shown");
            let at = middle(places(&runtime, button)[0]);
            press(&mut runtime, at);
            assert_eq!(done(&runtime).len(), 1, "the first press answers");
            wait(&mut runtime, pause);
            press(&mut runtime, at);
            settle(&mut runtime);
            let done = done(&runtime);
            assert_eq!(done.len(), 1, "{button} {pause}: {done:?}");
        }
    }
}

/// The approvals that wait, but for `without`, and nothing else.
pub(crate) fn only_approvals(runtime: &mut Runtime<App>, without: &str) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_deref().cloned().expect("a thread");
        let waits = |one: &&Arc<Item>| match &one.kind {
            Kind::Approval(approval) => approval.waiting.pending && one.id != without,
            _ => false,
        };
        let items: Vec<_> = thread.items.iter().filter(waits).cloned().collect();
        let items = items.into();
        view.thread = Some(Arc::new(ThreadView { items, ..thread }));
        main.show_at_once(view);
    });
}

/// The next one comes to where the answered one was, once that was said for a moment, and takes no
/// press until it has stood there.
#[test]
fn a_double_press_on_one_approval_does_not_answer_the_one_that_comes_up() {
    let mut under = 0;
    for button in ["approve", "decline"] {
        for pause in [0.3, 0.9, 1.3, 1.45, 1.6] {
            let mut runtime = beside(another);
            only_approvals(&mut runtime, "");
            settle(&mut runtime);
            stands(&mut runtime);
            let at = middle(places(&runtime, button)[0]);
            press(&mut runtime, at);
            assert_eq!(done(&runtime), ["decided delete"]);
            only_approvals(&mut runtime, "delete");
            wait(&mut runtime, pause);
            let now = places(&runtime, button);
            under += usize::from(now.iter().any(|rect| has(*rect, at)));
            press(&mut runtime, at);
            settle(&mut runtime);
            assert_eq!(done(&runtime), ["decided delete"], "{button}, {pause} s");
        }
    }
    println!("the other card's button was under the pointer {under} times");
    assert!(under > 0, "the other card comes up to it");
}

/// Who presses again and again without a rest answers the first request alone, however long that
/// goes on. After a rest a press is for what is there now.
#[test]
fn a_row_of_presses_answers_one_request() {
    for button in ["approve", "decline"] {
        for pause in [0.12, 0.25, 0.6] {
            let mut runtime = beside(another);
            only_approvals(&mut runtime, "");
            settle(&mut runtime);
            stands(&mut runtime);
            let at = middle(places(&runtime, button)[0]);
            press(&mut runtime, at);
            assert_eq!(done(&runtime), ["decided delete"]);
            only_approvals(&mut runtime, "delete");
            for _ in 0..7 {
                wait(&mut runtime, pause);
                press(&mut runtime, at);
            }
            assert_eq!(done(&runtime), ["decided delete"], "{button}, {pause} s");
            wait(&mut runtime, 2.0);
            assert!(has(places(&runtime, button)[0], at), "it is under it");
            press(&mut runtime, at);
            assert_eq!(done(&runtime).len(), 2, "{button}, {pause} s, after a rest");
        }
    }
}

/// Stop is heard in a row of presses, as soon as the time of the first is over.
#[test]
fn stop_is_heard_in_a_row_of_presses() {
    let mut runtime = scene("queue");
    runtime.click("message");
    enter_text(&mut runtime, "Only the oldest ones.");
    settle(&mut runtime);
    let at = middle(places(&runtime, "send")[0]);
    for _ in 0..5 {
        press(&mut runtime, at);
        wait(&mut runtime, 0.25);
    }
    assert_eq!(done(&runtime)[..2], ["sent", "stopped"]);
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
    stands(&mut runtime);
    let [decline, approve] = ["decline", "approve"].map(|key| middle(places(&runtime, key)[0]));
    let beside = [decline[0], decline[1] - 40.0];
    press(&mut runtime, beside);
    press(&mut runtime, approve);
    assert_eq!(done(&runtime).len(), 1, "{:?}", done(&runtime));
}
