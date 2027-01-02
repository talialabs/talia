//! What an agent writes comes under what one reads, and all of it glides up to the new end, as in T3
//! Code. The new words are there in the first frame; who reads further up stands still in each.

use std::sync::Arc;

use rune::{ElementInfo, Runtime};
use serde_json::{Value, json};
use talia_native::app::{self, App};
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ThreadView};

use crate::forks::side_faults::{ASIDE, item, open_aside};
use crate::send_flow::{aside_says, server_says, time_goes_on};
use crate::window::main_of;
use crate::{FRAME, SIZE, goes_on, scene_in, settle};

const NARROW: (f32, f32) = (400.0, 860.0);
/// It stands before what comes, and is what one watches.
const MARK: &str = "The mark is here.";
const WORDS: &str = "The keeper counts the gulls and writes the number down, then the lamp is lit \
    and the door is shut, and whoever comes by later finds the book open at the page of the day.";
const CODE: &str = "```rust\nfn gulls() -> u32 {\n    let day = today();\n    let seen = book(day);\n    \
    seen.len()\n}\n```";
const TABLE: &str =
    "| Hour | Gulls |\n| --- | --- |\n| 9 | 14 |\n| 10 | 11 |\n| 11 | 30 |\n| 12 | 8 |";
/// The frames in which a glide has ended for sure: three times what Rune's takes by eye.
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

/// The next frames, with the place of the mark in each. Nobody is told meanwhile that the end is
/// out of sight.
fn film(runtime: &mut Runtime<App>, frames: usize) -> Vec<f32> {
    { 0..frames }
        .map(|at| {
            time_goes_on(runtime);
            runtime.frame(FRAME);
            assert!(!main_of(runtime).navigate.away, "frame {at}");
            top(runtime, MARK)
        })
        .collect()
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

/// It goes up, never back, in no frame by a great part of the way, and is there in a third of a
/// second, all but a point.
fn glides(what: &str, before: f32, film: &[f32]) -> f32 {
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
    assert!(film[24] < end + 2.0, "{what}: {before} {film:?}");
    far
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
            glides(&what, before, &all);
            assert!(pinned(&runtime), "{what}");
        }
    }
}

/// The next one comes before the first is at its place: no stop, and no jump.
#[test]
fn the_next_paragraph_goes_on_from_where_it_is() {
    for apart in [3, 6, 10, 16] {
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
        glides(&what, before, &all);
    }
}

/// An answer that is faster than one reads: it moves in every frame, and its end is never far off.
#[test]
fn a_fast_answer_is_not_left_behind() {
    const SAID: usize = 20;
    let mut runtime = writes("scroll-writes", SIZE);
    let before = top(&runtime, MARK);
    let mut all = Vec::new();
    for at in 0..SAID {
        says(&mut runtime, &format!("fast-{at}"), "One more line.");
        all.extend(film(&mut runtime, 4));
    }
    let wrote = all.len();
    all.extend(film(&mut runtime, DONE));
    glides("fast", before, &all);
    let each = (before - all[all.len() - 1]) / SAID as f32;
    for (frame, now) in all[..wrote].iter().enumerate() {
        let said = (frame / 4 + 1) as f32 * each;
        assert!(
            said - (before - now) < each * 4.0 + 1.0,
            "frame {frame}: {each} {before} {all:?}"
        );
    }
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

/// With reduced motion it is there at once, and so it is under a button that is held, as by who
/// selects words.
#[test]
fn it_lands_where_nothing_may_move() {
    for held in [false, true] {
        let mut runtime = writes("scroll-writes", SIZE);
        if held {
            runtime.pointer_down(SIZE.0 / 2.0, 300.0);
            runtime.frame(FRAME);
        } else {
            runtime.set_system_reduced_motion(true);
            settle(&mut runtime);
        }
        let before = top(&runtime, MARK);
        says(&mut runtime, "one", WORDS);
        let all = film(&mut runtime, DONE);
        assert!(before - all[0] > 20.0, "held {held}: {before} {all:?}");
        let stands = all.iter().all(|now| (now - all[0]).abs() < 0.6);
        assert!(stands, "held {held}: {before} {all:?}");
    }
}

/// The turn ends while its last words glide: they are at their place afterwards, without a jump.
#[test]
fn the_end_of_the_turn_does_not_jump() {
    const LAST: &str = "That was the last gull.";
    for size in [SIZE, NARROW] {
        let mut runtime = writes("scroll-writes", size);
        says(&mut runtime, "last", LAST);
        film(&mut runtime, 4);
        let mut at = top(&runtime, LAST);
        server_says(&mut runtime, |thread, _| {
            run_is(thread, RunStatus::Completed);
        });
        let mut all = vec![at];
        for _ in 0..DONE {
            time_goes_on(&mut runtime);
            runtime.frame(FRAME);
            let now = top(&runtime, LAST);
            all.push(now);
            assert!((now - at).abs() < 20.0, "{size:?}: {all:?}");
            at = now;
        }
        assert!(!main_of(&runtime).navigate.away, "{size:?}");
        assert!(pinned(&runtime), "{size:?}");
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
        glides(&format!("pane {pane}"), before[pane], &of);
    }
}

#[test]
fn a_side_chat_glides_too() {
    let mut runtime = scene_in("tools", SIZE, goes_on);
    open_aside(&mut runtime);
    let runs = json!([{"id": "run", "status": "running", "startedAt": "2026-12-21T11:58:00.000Z"}]);
    let answer = |id: &str, text: &str| {
        let more = json!({"text": text, "streaming": true, "createdBy": "agent"});
        item(id, "assistant_message", more)
    };
    let mut said: Vec<Value> = { 0..12 }
        .map(|at| answer(&format!("early-{at}"), WORDS))
        .collect();
    said.push(answer("mark", MARK));
    aside_says(&mut runtime, 100, &said, &runs);
    settle(&mut runtime);
    let before = top(&runtime, MARK);
    said.push(answer("next", WORDS));
    aside_says(&mut runtime, 101, &said, &runs);
    let all: Vec<f32> = { 0..DONE }
        .map(|_| {
            time_goes_on(&mut runtime);
            runtime.frame(FRAME);
            top(&runtime, MARK)
        })
        .collect();
    glides("the side chat", before, &all);
    assert!(
        main_of(&runtime).side_running(ASIDE),
        "the chat works all the while"
    );
}
