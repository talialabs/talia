//! What an agent writes comes under what one reads, and all of it glides up to the new end, as in T3
//! Code. The new words are there in the first frame; who reads further up stands still in each.

use std::sync::Arc;

use rune::{ElementInfo, Key, KeyEvent, Mods, RenderTier, Runtime, TouchPhase, WheelEvent};
use serde_json::{Value, json};
use talia_native::app::{self, App};
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ThreadView};

use crate::forks::side_faults::{ASIDE, item, open_aside};
use crate::send_flow::{aside_says, comes, server_says, time_goes_on};
use crate::window::main_of;
use crate::{FRAME, SIZE, goes_on, later, scene_in, settle};

const NARROW: (f32, f32) = (400.0, 860.0);
/// It stands before what comes, and is what one watches.
pub(crate) const MARK: &str = "The mark is here.";
pub(crate) const WORDS: &str = "The keeper counts the gulls and writes the number down, then the lamp is lit \
    and the door is shut, and whoever comes by later finds the book open at the page of the day.";
const CODE: &str = "```rust\nfn gulls() -> u32 {\n    let day = today();\n    let seen = book(day);\n    \
    seen.len()\n}\n```";
const TABLE: &str =
    "| Hour | Gulls |\n| --- | --- |\n| 9 | 14 |\n| 10 | 11 |\n| 11 | 30 |\n| 12 | 8 |";
/// The frames in which a glide has ended for sure, and one that was stopped is known to be.
const DONE: usize = 60;

/// The agent says more under what it has said.
fn more(thread: &mut ThreadView, id: &str, text: &str) {
    let mut items = thread.items.to_vec();
    let last = { items.iter().rev() }.find(|one| matches!(one.kind, Kind::Assistant { .. }));
    let mut next = Item::clone(last.expect("an answer"));
    next.id = id.to_owned();
    next.run = thread.runs.last().map(|run| run.id.clone());
    next.status = Status::Running;
    next.kind = Kind::Assistant {
        text: text.to_owned(),
        streaming: true,
    };
    items.push(Arc::new(next));
    thread.items = items.into();
}

fn run_is(thread: &mut ThreadView, status: RunStatus) {
    let mut runs = thread.runs.to_vec();
    runs.last_mut().expect("a turn").status = status;
    thread.runs = runs.into();
}

fn says(runtime: &mut Runtime<App>, id: &str, text: &str) {
    server_says(runtime, |thread, _| more(thread, id, text));
}

fn read_in(runtime: &Runtime<App>, words: &str, from: f32) -> Option<f32> {
    let all = runtime.elements();
    let reads = |one: &&ElementInfo| {
        let text = one.text.as_deref();
        !one.exiting && one.rect[0] >= from && text.is_some_and(|text| text.contains(words))
    };
    { all.iter() }.find(reads).map(|one| one.rect[1])
}

fn top(runtime: &Runtime<App>, words: &str) -> f32 {
    read_in(runtime, words, 0.0).unwrap_or_else(|| panic!("{words:?} is not drawn"))
}

fn pinned(runtime: &Runtime<App>) -> bool {
    runtime.scroll_pinned(&main_of(runtime).scroll_key()) == Some(true)
}

/// The next frames, with the place of the mark in each.
pub(crate) fn watch(runtime: &mut Runtime<App>, frames: usize) -> Vec<f32> {
    watch_of(runtime, MARK, frames)
}

fn watch_of(runtime: &mut Runtime<App>, mark: &str, frames: usize) -> Vec<f32> {
    { 0..frames }
        .map(|_| {
            time_goes_on(runtime);
            runtime.frame(FRAME);
            top(runtime, mark)
        })
        .collect()
}

/// The same, and nobody is told meanwhile that the end is out of sight.
fn film(runtime: &mut Runtime<App>, frames: usize) -> Vec<f32> {
    let one = |at: usize| {
        let now = watch(runtime, 1)[0];
        assert!(!main_of(runtime).navigate.away, "frame {at}");
        now
    };
    { 0..frames }.map(one).collect()
}

fn stands(what: &str, film: &[f32]) {
    let same = film.iter().all(|now| (now - film[0]).abs() < 0.6);
    assert!(same, "{what}: {film:?}");
}

/// A turn that writes at the end of eighty, with the mark as its last words.
fn writes(scene: &str, size: (f32, f32)) -> Runtime<App> {
    let mut runtime = scene_in(scene, size, goes_on);
    says(&mut runtime, "mark", MARK);
    for _ in 0..DONE {
        time_goes_on(&mut runtime);
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    runtime
}

/// It goes up, never back, in no frame by a great part of the way, and is there a third of a second
/// after the last words, which came in this frame.
pub(crate) fn glides(what: &str, before: f32, film: &[f32], last: usize) {
    let end = *film.last().expect("a frame");
    let far = before - end;
    assert!(far > 20.0, "{what}: {before} {film:?}");
    let mut at = before;
    for (frame, now) in film.iter().enumerate() {
        let by = at - now;
        assert!(by > -0.6, "{what}, frame {frame}: {before} {film:?}");
        assert!(
            by <= far * 0.2 + 1.0,
            "{what}, frame {frame}: {before} {film:?}"
        );
        at = *now;
    }
    assert!(film[2] > end + far * 0.4, "{what}: {before} {film:?}");
    assert!(film[last + 20] < end + 1.0, "{what}: {before} {film:?}");
}

#[test]
fn what_is_written_glides_to_its_end() {
    for size in [SIZE, NARROW] {
        let mut runtime = writes("scroll-writes", size);
        for (id, text, seen) in [
            ("words", WORDS, "counts the gulls"),
            ("code", CODE, "today"),
            ("table", TABLE, "Hour"),
            ("more", WORDS, "counts the gulls"),
        ] {
            let what = format!("{id} {size:?}");
            let before = top(&runtime, MARK);
            says(&mut runtime, id, text);
            let mut all = film(&mut runtime, 1);
            // Whole and there, and not faded in.
            assert!(read_in(&runtime, seen, 0.0).is_some(), "{what}");
            all.extend(film(&mut runtime, DONE));
            glides(&what, before, &all, 0);
            assert!(pinned(&runtime), "{what}");
        }
    }
}

/// The next one comes before the first is at its place: no stop, and no jump.
#[test]
fn the_next_paragraph_goes_on_from_where_it_is() {
    for apart in [3, 6, 10] {
        let mut runtime = writes("scroll-writes", SIZE);
        let before = top(&runtime, MARK);
        says(&mut runtime, "one", WORDS);
        let mut all = film(&mut runtime, apart);
        says(&mut runtime, "two", CODE);
        all.extend(film(&mut runtime, DONE));
        let what = format!("{apart} frames apart");
        let mut at = before;
        let steps = all.iter().map(|now| std::mem::replace(&mut at, *now) - now);
        let steps: Vec<f32> = steps.collect();
        // As fast as it was, but for what it slows down in any frame.
        let (was, is) = (steps[apart - 1], steps[apart]);
        assert!(is >= was * 0.6 - 0.6, "{what}: {steps:?}");
        glides(&what, before, &all, apart);
    }
}

/// An answer that is faster than one reads is drawn sixty times a second only for a moment: then each
/// of its lines is there at once, and nothing moves between two of them.
#[test]
fn a_fast_answer_soon_lands_line_by_line() {
    const SAID: usize = 30;
    let mut runtime = writes("scroll-writes", SIZE);
    let before = top(&runtime, MARK);
    let mut all = Vec::new();
    for at in 0..SAID {
        says(&mut runtime, &format!("fast-{at}"), "One more line.");
        all.extend(film(&mut runtime, 4));
    }
    let each = (before - all[all.len() - 1]) / SAID as f32;
    let mut at = before;
    for (frame, now) in all.iter().enumerate() {
        assert!(at - now > -0.6, "frame {frame}: {before} {all:?}");
        let said = (frame / 4 + 1) as f32 * each;
        let behind = said - (before - now);
        assert!(behind < each * 4.0 + 1.0, "frame {frame}: {before} {all:?}");
        // The first words of the last second came after the longest way.
        if frame >= 48 {
            assert!(behind < 1.0, "frame {frame}: {before} {all:?}");
        }
        at = *now;
    }
    assert!(pinned(&runtime));
    // After a pause it glides again.
    film(&mut runtime, DONE);
    let before = top(&runtime, MARK);
    says(&mut runtime, "slow", WORDS);
    glides("after a pause", before, &film(&mut runtime, DONE), 0);
}

/// What comes soon after the one before is there at once: each drawing of a glide costs as much as one
/// of a scroll.
#[test]
fn what_comes_soon_after_lands() {
    let mut runtime = writes("scroll-writes", SIZE);
    says(&mut runtime, "one", WORDS);
    film(&mut runtime, 30);
    let before = top(&runtime, MARK);
    says(&mut runtime, "two", WORDS);
    let all = film(&mut runtime, DONE);
    assert!(before - all[0] > 20.0, "{before} {all:?}");
    stands("soon after", &all);
}

/// News that take no room, as of a run that goes on, leave it ready for the words after them.
#[test]
fn news_without_words_do_not_take_the_next_glide() {
    let mut runtime = writes("scroll-writes", SIZE);
    server_says(&mut runtime, |thread, _| {
        thread.items = thread.items.to_vec().into();
    });
    runtime.frame(FRAME);
    let before = top(&runtime, MARK);
    says(&mut runtime, "one", WORDS);
    glides("after news", before, &film(&mut runtime, DONE), 0);
}

/// Who has scrolled up reads on there, before, while and after it glides.
#[test]
fn what_is_read_further_up_stands() {
    for (size, mid) in [(SIZE, false), (SIZE, true), (NARROW, false), (NARROW, true)] {
        let what = format!("{size:?}, out of the glide: {mid}");
        let mut runtime = writes("scroll-writes", size);
        says(&mut runtime, "one", WORDS);
        film(&mut runtime, if mid { 4 } else { DONE });
        runtime.wheel(size.0 / 2.0, 400.0, 260.0);
        settle(&mut runtime);
        assert!(main_of(&runtime).navigate.away, "{what}");
        let before = top(&runtime, MARK);
        for (id, text) in [("two", CODE), ("three", TABLE)] {
            says(&mut runtime, id, text);
            for frame in 0..DONE {
                time_goes_on(&mut runtime);
                runtime.frame(FRAME);
                let now = top(&runtime, MARK);
                assert!(
                    (now - before).abs() < 0.6,
                    "{what}, {id}, frame {frame}: {before} {now}"
                );
            }
        }
        assert!(main_of(&runtime).navigate.away, "{what}");
    }
}

#[test]
fn with_reduced_motion_it_is_there_at_once() {
    let mut runtime = writes("scroll-writes", SIZE);
    runtime.set_system_reduced_motion(true);
    settle(&mut runtime);
    let before = top(&runtime, MARK);
    says(&mut runtime, "one", WORDS);
    let all = film(&mut runtime, DONE);
    assert!(before - all[0] > 20.0, "{before} {all:?}");
    stands("reduced motion", &all);
}

/// Without a graphics chip each frame of a glide costs the processor much. The painter may fall back
/// while the window is open, and come back.
#[test]
fn it_glides_only_where_a_graphics_chip_draws() {
    let mut runtime = writes("scroll-writes", SIZE);
    let painters = [
        (None, true),
        (Some(RenderTier::HardwareGpu), true),
        (Some(RenderTier::SoftwareGpu), false),
        (Some(RenderTier::HardwareGpu), true),
        (Some(RenderTier::SoftwareCpu), false),
    ];
    for (at, (painter, moves)) in painters.into_iter().enumerate() {
        let what = format!("{at}: {painter:?}");
        runtime.set_render_tier(painter);
        // What came before has carried the mark off: each round has its own.
        let mark = format!("{MARK} {at}");
        says(&mut runtime, &format!("mark-{at}"), &mark);
        time_goes_on(&mut runtime);
        runtime.frame(FRAME);
        watch_of(&mut runtime, &mark, DONE);
        let before = top(&runtime, &mark);
        says(&mut runtime, &format!("words-{at}"), WORDS);
        let all = watch_of(&mut runtime, &mark, DONE);
        if moves {
            glides(&what, before, &all, 0);
        } else {
            assert!(before - all[0] > 20.0, "{what}: {before} {all:?}");
            stands(&what, &all);
        }
        assert!(pinned(&runtime), "{what}");
    }

    // Under a button that is held it waits there too, and lands when it is let go.
    let (x, y) = (SIZE.0 / 2.0, 300.0);
    let mark = format!("{MARK} 4");
    runtime.pointer_down(x, y);
    watch_of(&mut runtime, &mark, 1);
    let before = top(&runtime, &mark);
    says(&mut runtime, "held", WORDS);
    stands(
        "held",
        &[vec![before], watch_of(&mut runtime, &mark, DONE)].concat(),
    );
    runtime.pointer_up(x, y);
    // A frame for the press that ends, and one for the way.
    watch_of(&mut runtime, &mark, 2);
    let after = watch_of(&mut runtime, &mark, DONE);
    assert!(before - after[0] > 20.0, "{before} {after:?}");
    stands("let go", &after);
}

/// Who selects words or presses a button has them stand, and the way goes on when they let go.
#[test]
fn nothing_moves_under_a_button_that_is_held() {
    for mid in [false, true] {
        let what = format!("pressed on its way: {mid}");
        let mut runtime = writes("scroll-writes", SIZE);
        let (x, y) = (SIZE.0 / 2.0, 300.0);
        if mid {
            says(&mut runtime, "one", WORDS);
            film(&mut runtime, 4);
        }
        runtime.pointer_down(x, y);
        film(&mut runtime, 1);
        let before = top(&runtime, MARK);
        says(&mut runtime, "two", CODE);
        let mut all = film(&mut runtime, DONE);
        says(&mut runtime, "three", TABLE);
        all.extend(film(&mut runtime, DONE));
        all.insert(0, before);
        stands(&what, &all);
        runtime.pointer_up(x, y);
        let all = film(&mut runtime, DONE);
        glides(&what, before, &all, 0);
        assert!(pinned(&runtime), "{what}");
    }
}

/// Nothing tells of a finger that is taken away.
#[test]
fn it_glides_after_a_tap_with_a_finger() {
    let mut runtime = writes("scroll-writes", SIZE);
    let (x, y) = (SIZE.0 / 2.0, 300.0);
    runtime.touch(1, TouchPhase::Started, x, y, 0.0);
    film(&mut runtime, 3);
    runtime.touch(1, TouchPhase::Ended, x, y, 0.05);
    film(&mut runtime, DONE);
    let before = top(&runtime, MARK);
    says(&mut runtime, "one", WORDS);
    let all = film(&mut runtime, DONE);
    glides("after a tap", before, &all, 0);
}

/// Who turns the wheel down on the way goes to the end, and along with what comes then.
#[test]
fn a_wheel_that_goes_down_leaves_nobody_behind() {
    let mut runtime = writes("scroll-writes", SIZE);
    for (id, text) in [("one", CODE), ("two", TABLE)] {
        says(&mut runtime, id, text);
        film(&mut runtime, 2);
    }
    for _ in 0..30 {
        runtime.wheel(SIZE.0 / 2.0, 400.0, -2.0);
        film(&mut runtime, 1);
    }
    film(&mut runtime, DONE);
    assert!(pinned(&runtime));
    let before = top(&runtime, MARK);
    says(&mut runtime, "three", WORDS);
    let all = film(&mut runtime, DONE);
    glides("after the wheel", before, &all, 0);
}

/// One notch up, in the very frame that hears the next words: who scrolls up stays there, and is
/// offered the way to the end. Also when the wheel has just been turned down.
#[test]
fn a_notch_up_wins_over_words_that_come_with_it() {
    for (notch, downs) in [(true, 0), (false, 0), (true, 4), (false, 4)] {
        let what = format!("a notch: {notch}, after {downs} down");
        let mut runtime = writes("scroll-writes", SIZE);
        runtime.set_wheel_glide(notch);
        let turns = |runtime: &mut Runtime<App>, by: f32| {
            let mut event = WheelEvent::new(0.0, by * 60.0).at(SIZE.0 / 2.0, 400.0);
            event.notch = notch;
            event.ticks = Some(by);
            runtime.wheel_event(event);
        };
        for _ in 0..downs {
            turns(&mut runtime, -1.0);
            film(&mut runtime, 1);
        }
        let before = top(&runtime, MARK);
        later(FRAME);
        turns(&mut runtime, 1.0);
        comes(&mut runtime, |thread, _| more(thread, "one", WORDS));
        runtime.frame(FRAME);
        let mut all = vec![before, top(&runtime, MARK)];
        all.extend(watch(&mut runtime, DONE));
        let goes_up = all.windows(2).any(|two| two[1] < two[0] - 0.6);
        assert!(!goes_up, "{what}: {all:?}");
        assert!(all[DONE] > before + 30.0, "{what}: {all:?}");
        assert!(main_of(&runtime).navigate.away, "{what}");

        // And what comes then moves nothing.
        says(&mut runtime, "two", CODE);
        stands(&what, &watch(&mut runtime, DONE));
    }
}

/// A finger that is put down, or a field that the keyboard goes to, ends the glide without a word:
/// the way to the end is offered then, and what comes moves nothing.
#[test]
fn what_something_else_has_stopped_is_known_to_stand() {
    for up in [false, true] {
        let what = format!("scrolled up: {up}");
        let mut runtime = writes("scroll-writes", SIZE);
        for (id, text) in [("one", WORDS), ("two", CODE)] {
            says(&mut runtime, id, text);
            film(&mut runtime, 2);
        }
        runtime.update(|app, tx| {
            let timeline = app.main().expect("paired").scroll_key();
            if up {
                tx.scroll_page(timeline, -1);
            } else {
                tx.stop_scroll(timeline);
            }
        });
        for _ in 0..DONE {
            time_goes_on(&mut runtime);
            runtime.frame(FRAME);
        }
        assert!(main_of(&runtime).navigate.away, "{what}");
        if !up {
            says(&mut runtime, "three", TABLE);
            stands(&what, &watch(&mut runtime, DONE));
            assert!(main_of(&runtime).navigate.away, "{what}");
        }
    }
}

/// The keyboard goes back from the message field while it glides: either it is at its end
/// afterwards, or the way there is offered.
#[test]
fn the_keyboard_does_not_strand_it() {
    let mut runtime = writes("scroll-writes", SIZE);
    runtime.click("message");
    settle(&mut runtime);
    for at in 0..14 {
        if at % 3 == 0 {
            says(&mut runtime, &format!("more-{at}"), WORDS);
        }
        runtime.key(KeyEvent {
            key: Key::Tab,
            mods: Mods {
                shift: true,
                ..Mods::default()
            },
        });
        for _ in 0..3 {
            time_goes_on(&mut runtime);
            runtime.frame(FRAME);
        }
    }
    for _ in 0..DONE {
        time_goes_on(&mut runtime);
        runtime.frame(FRAME);
    }
    assert_ne!(pinned(&runtime), main_of(&runtime).navigate.away);
}

/// A turn that ends with a plan: the plan glides, and its end brings no jump.
#[test]
fn a_turn_that_ends_with_a_plan_glides() {
    let mut runtime = writes("scroll-writes", SIZE);
    let before = top(&runtime, MARK);
    server_says(&mut runtime, |thread, _| {
        more(thread, "plan", "");
        let mut items = thread.items.to_vec();
        let plan = Arc::make_mut(items.last_mut().expect("the plan"));
        plan.kind = Kind::Plan {
            text: format!("# Count the gulls\n\n{WORDS}"),
            streaming: true,
        };
        thread.items = items.into();
    });
    glides("a plan", before, &film(&mut runtime, DONE), 0);
    server_says(&mut runtime, |thread, _| {
        let mut items = thread.items.to_vec();
        let plan = Arc::make_mut(items.last_mut().expect("the plan"));
        plan.status = Status::Done;
        if let Kind::Plan { streaming, .. } = &mut plan.kind {
            *streaming = false;
        }
        thread.items = items.into();
        run_is(thread, RunStatus::Completed);
    });
    stands("the turn is over", &film(&mut runtime, DONE));
    assert!(pinned(&runtime));
}

/// The turn ends while its last words glide: they get to the same place as after a turn that ended
/// at rest, and on the way no frame moves them by more than that end does there.
#[test]
fn the_end_of_the_turn_does_not_jump() {
    const LAST: &str = "That was the last gull.";
    for size in [SIZE, NARROW] {
        let ends = |mid: bool| {
            let mut runtime = writes("scroll-writes", size);
            says(&mut runtime, "last", LAST);
            film(&mut runtime, if mid { 4 } else { DONE });
            let mut all = vec![top(&runtime, LAST)];
            server_says(&mut runtime, |thread, _| {
                run_is(thread, RunStatus::Completed);
            });
            for _ in 0..DONE {
                time_goes_on(&mut runtime);
                runtime.frame(FRAME);
                all.push(top(&runtime, LAST));
            }
            assert!(!main_of(&runtime).navigate.away, "{size:?}");
            assert!(pinned(&runtime), "{size:?}");
            all
        };
        let rest = ends(false);
        // The line that says "Working" goes, and the buttons under the answer are lower.
        let by = rest[DONE] - rest[0];
        stands("at rest", &rest[1..]);
        let all = ends(true);
        assert!(
            (all[DONE] - rest[DONE]).abs() < 0.6,
            "{size:?}: {rest:?} {all:?}"
        );
        for two in all.windows(2) {
            let most = by.abs().max(20.0) + 0.6;
            assert!((two[1] - two[0]).abs() < most, "{size:?}: {by} {all:?}");
        }
    }
}

/// Two threads beside each other are written at the same time.
#[test]
fn each_pane_goes_along_with_its_own() {
    let mut runtime = scene_in("scroll-panes", SIZE, goes_on);
    let both = |runtime: &mut Runtime<App>, say: &dyn Fn(&mut ThreadView)| {
        runtime.update(|app, tx| {
            let main = app.main_mut().expect("paired");
            let mut view = main.view.clone();
            let mut thread = ThreadView::clone(view.thread.as_deref().expect("a thread"));
            say(&mut thread);
            view.thread = Some(Arc::new(thread));
            let beside = Arc::make_mut(&mut view.beside);
            let other = beside.get_mut("t2").expect("the other thread");
            let mut thread = ThreadView::clone(&other.thread);
            say(&mut thread);
            other.thread = Arc::new(thread);
            main.show_at_once(view);
            app::poll(app, 0.0, tx);
        });
    };
    let tops = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let marks = { all.iter() }.filter(|one| {
            let text = one.text.as_deref();
            !one.exiting && text.is_some_and(|text| text.contains(MARK))
        });
        let mut marks: Vec<[f32; 2]> = marks.map(|one| [one.rect[0], one.rect[1]]).collect();
        marks.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let [left, right] = marks[..] else {
            panic!("not one mark in each pane: {marks:?}")
        };
        [left[1], right[1]]
    };
    both(&mut runtime, &|thread| {
        run_is(thread, RunStatus::Running);
        more(thread, "mark", MARK);
    });
    for _ in 0..DONE {
        time_goes_on(&mut runtime);
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    let before = tops(&runtime);
    both(&mut runtime, &|thread| more(thread, "one", WORDS));
    let all: Vec<[f32; 2]> = { 0..DONE }
        .map(|_| {
            time_goes_on(&mut runtime);
            runtime.frame(FRAME);
            tops(&runtime)
        })
        .collect();
    for pane in [0, 1] {
        let of: Vec<f32> = all.iter().map(|at| at[pane]).collect();
        glides(&format!("pane {pane}"), before[pane], &of, 0);
    }
}

#[test]
fn a_side_chat_glides_too() {
    let mut runtime = scene_in("tools", SIZE, goes_on);
    open_aside(&mut runtime);
    let runs = json!([{"id": "run", "status": "running", "startedAt": "2026-12-21T11:58:00.000Z"}]);
    let answer = |id: &str, text: &str| {
        let more = json!({"text": text, "streaming": true});
        item(id, "assistant_message", more)
    };
    let mut said: Vec<Value> = { 0..12 }
        .map(|at| answer(&format!("early-{at}"), WORDS))
        .collect();
    said.push(answer("mark", MARK));
    aside_says(&mut runtime, 100, &said, &runs);
    watch(&mut runtime, DONE);
    let before = top(&runtime, MARK);
    said.push(answer("next", WORDS));
    aside_says(&mut runtime, 101, &said, &runs);
    let all = watch(&mut runtime, DONE);
    glides("the side chat", before, &all, 0);
    let main = main_of(&runtime);
    assert!(main.side_running(ASIDE), "the chat works all the while");
    assert!(!main.side_away(ASIDE));

    // Scrolled up on its way, it is known to be away from its end.
    said.push(answer("after", CODE));
    aside_says(&mut runtime, 102, &said, &runs);
    watch(&mut runtime, 4);
    let mark = { runtime.elements().into_iter() }.find(|one| {
        let text = one.text.as_deref();
        text.is_some_and(|text| text.contains(MARK))
    });
    runtime.wheel(mark.expect("the mark").rect[0] + 20.0, 400.0, 6.0);
    stands("scrolled up", &watch(&mut runtime, DONE));
    assert!(main_of(&runtime).side_away(ASIDE));
}
