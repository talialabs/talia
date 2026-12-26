//! A row or a heading on the pointer, seen on Rune's own clock: what gives way to it, and how it
//! gets to its place once it is let go.

use std::sync::Arc;

use rune::{Key, KeyEvent, Runtime};
use talia_native::app::App;
use talia_native_client::shell::Section;
use talia_native_client::shell::short_drag::Verb;

use crate::drag::order;
use crate::list_motion::{pin, put, told};
use crate::short_drag::{names, rect, short};
use crate::tidy::{full_list, list_rect};
use crate::{FRAME, scene, settle};

/// The short list with six pinned threads, `t30` on top: those are put in order by hand.
fn pinned() -> (Runtime<App>, tempfile::TempDir) {
    let (mut runtime, folder) = short("several");
    full_list(&mut runtime, &[]);
    told(&mut runtime, |shell| {
        for id in ["t25", "t26", "t27", "t28", "t29", "t30"] {
            pin(shell, id);
        }
    });
    settle(&mut runtime);
    (runtime, folder)
}

fn cards() -> Runtime<App> {
    let mut runtime = scene("several");
    full_list(&mut runtime, &[]);
    runtime
}

/// Where the card of a thread is, and how much of it is seen.
pub(crate) fn card(runtime: &Runtime<App>, id: &str) -> ([f32; 4], f32) {
    let mut all = runtime.elements().into_iter();
    let card = all.find(|one| {
        let of = one.path.strip_suffix("/card").unwrap_or_default();
        let row = of.rsplit('/').next().unwrap_or_default();
        !one.exiting && row.split('~').next() == Some(id)
    });
    let card = card.unwrap_or_else(|| panic!("no card of {id}"));
    (card.rect, card.opacity)
}

fn frames(runtime: &mut Runtime<App>, count: usize) {
    for _ in 0..count {
        runtime.frame(FRAME);
    }
}

#[track_caller]
fn near(is: f32, should: f32) {
    assert!((is - should).abs() < 0.75, "{is} instead of {should}");
}

#[track_caller]
fn between(at: f32, from: f32, to: f32) {
    let (low, high) = (from.min(to), from.max(to));
    assert!(low + 1.0 < at && at < high - 1.0, "{at} of {from} to {to}");
}

/// Presses a row 40 from its left edge and `down` below its upper one, and moves it by so much.
fn take(runtime: &mut Runtime<App>, row: [f32; 4], down: f32, by: [f32; 2]) -> [f32; 2] {
    let from = [row[0] + 40.0, row[1] + down];
    runtime.pointer_move(from[0], from[1]);
    runtime.pointer_down(from[0], from[1]);
    runtime.frame(FRAME);
    runtime.pointer_move(from[0], from[1] + 8.0 * by[1].signum());
    runtime.frame(FRAME);
    let to = [from[0] + by[0], from[1] + by[1]];
    runtime.pointer_move(to[0], to[1]);
    to
}

/// From one row of the short list to the next.
fn pitch(runtime: &Runtime<App>) -> f32 {
    rect(runtime, "t28")[1] - rect(runtime, "t29")[1]
}

#[test]
fn the_rows_of_the_short_list_give_way_to_the_one_on_the_pointer() {
    let (mut runtime, _folder) = pinned();
    let (high, first) = (pitch(&runtime), rect(&runtime, "t30"));
    let top = |runtime: &Runtime<App>, id: &str| rect(runtime, id)[1];
    // Over the second row, which goes up to where the first one was.
    let at = take(&mut runtime, first, first[3] / 2.0, [0.0, high]);
    runtime.frame(0.0);
    near(top(&runtime, "t29"), first[1] + high);
    frames(&mut runtime, 6);
    between(top(&runtime, "t29"), first[1] + high, first[1]);
    near(top(&runtime, "t28"), first[1] + 2.0 * high);
    // 200 ms, and not the 150 of the list's other movements.
    frames(&mut runtime, 4);
    between(top(&runtime, "t29") + 0.9, first[1] + high, first[1]);
    frames(&mut runtime, 3);
    near(top(&runtime, "t29"), first[1]);

    // On to the third, and back before that has gone far: it turns where it is.
    runtime.pointer_move(at[0], at[1] + high);
    frames(&mut runtime, 5);
    let turned = top(&runtime, "t28");
    between(turned, first[1] + 2.0 * high, first[1] + high);
    runtime.pointer_move(at[0], at[1]);
    runtime.frame(0.0);
    near(top(&runtime, "t28"), turned);
    settle(&mut runtime);
    near(top(&runtime, "t28"), first[1] + 2.0 * high);
    near(top(&runtime, "t29"), first[1]);
}

#[test]
fn a_row_let_go_in_the_short_list_glides_from_the_pointer_to_its_place() {
    let (mut runtime, _folder) = pinned();
    let (high, first) = (pitch(&runtime), rect(&runtime, "t30"));
    let by = [30.0, high + 9.0];
    let at = take(&mut runtime, first, 5.0, by);
    settle(&mut runtime);
    runtime.pointer_up(at[0], at[1]);
    runtime.frame(0.0);
    let there = rect(&runtime, "t30");
    near(there[0], first[0] + by[0]);
    near(there[1], first[1] + by[1]);
    frames(&mut runtime, 4);
    let on_its_way = rect(&runtime, "t30");
    between(on_its_way[0], first[0] + by[0], first[0]);
    between(on_its_way[1], first[1] + by[1], first[1] + high);
    // The others are where they were all along, and it is there after 150 ms.
    near(rect(&runtime, "t29")[1], first[1]);
    frames(&mut runtime, 6);
    near(rect(&runtime, "t30")[0], first[0]);
    near(rect(&runtime, "t30")[1], first[1] + high);
    let all = names(&runtime);
    let place = |name: &str| all.iter().position(|one| one == name);
    assert!(
        place("t29") < place("t30") && place("t30") < place("t28"),
        "{all:?}"
    );
}

/// Where it is let go is what was shown, wherever it is held.
#[test]
fn a_row_held_by_its_lower_edge_lands_where_the_list_made_room() {
    let (mut runtime, _folder) = pinned();
    let (high, first) = (pitch(&runtime), rect(&runtime, "t30"));
    // The middle of the row is not past the middle between the two, and the pointer is.
    let at = take(&mut runtime, first, first[3] - 4.0, [0.0, high * 0.4]);
    settle(&mut runtime);
    near(rect(&runtime, "t29")[1], first[1] + high);
    runtime.pointer_up(at[0], at[1]);
    settle(&mut runtime);
    near(rect(&runtime, "t30")[1], first[1]);
    near(rect(&runtime, "t29")[1], first[1] + high);
}

#[test]
fn escape_over_the_list_takes_the_row_back_to_where_it_was() {
    let (mut runtime, _folder) = pinned();
    let (high, first) = (pitch(&runtime), rect(&runtime, "t30"));
    take(&mut runtime, first, 5.0, [0.0, 2.0 * high]);
    settle(&mut runtime);
    near(rect(&runtime, "t28")[1], first[1] + high);
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.frame(0.0);
    near(rect(&runtime, "t30")[1], first[1] + 2.0 * high);
    near(rect(&runtime, "t28")[1], first[1] + high);
    frames(&mut runtime, 4);
    between(rect(&runtime, "t30")[1], first[1] + 2.0 * high, first[1]);
    between(
        rect(&runtime, "t28")[1],
        first[1] + high,
        first[1] + 2.0 * high,
    );
    frames(&mut runtime, 6);
    near(rect(&runtime, "t30")[1], first[1]);
    near(rect(&runtime, "t28")[1], first[1] + 2.0 * high);
}

#[test]
fn a_row_let_go_beside_the_list_stands_in_its_place_at_once() {
    let (mut runtime, _folder) = pinned();
    let first = rect(&runtime, "t30");
    take(&mut runtime, first, 5.0, [10.0, 30.0]);
    settle(&mut runtime);
    let [x, _, wide, _] = list_rect(&runtime);
    let beside = [x + wide + 60.0, first[1] + 40.0];
    runtime.pointer_move(beside[0], beside[1]);
    settle(&mut runtime);
    runtime.pointer_up(beside[0], beside[1]);
    runtime.frame(0.0);
    near(rect(&runtime, "t30")[0], first[0]);
    near(rect(&runtime, "t30")[1], first[1]);
}

/// Where the words of the heading "Snoozed" are painted, from its corner.
fn heading(runtime: &Runtime<App>) -> ([f32; 4], Vec<[f32; 4]>) {
    let mut all = runtime.elements().into_iter();
    let one = all.find(|one| {
        one.label
            .as_deref()
            .is_some_and(|it| it.starts_with("Snoozed"))
    });
    let at = one.expect("the heading").rect;
    let within = |rect: &[f32; 4]| {
        let middle = [rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0];
        (at[0]..at[0] + 90.0).contains(&middle[0])
            && (at[1]..at[1] + at[3]).contains(&middle[1])
            && rect[2] < 20.0
    };
    let words = runtime.instances().iter().map(|one| one.rect);
    let words = { words.filter(within) }
        .map(|[x, y, w, h]| [x - at[0], y - at[1], w, h])
        .collect();
    (at, words)
}

/// Leaves six threads outside the shelf.
fn snooze(runtime: &mut Runtime<App>) {
    told(runtime, |shell| {
        for at in 1..=24 {
            put(shell, &format!("t{at}"), Section::Snoozed);
        }
    });
    settle(runtime);
}

/// Another list of the sidebar begins there, and is painted after the one the row is from.
#[track_caller]
fn passes_over_the_shelf(runtime: &mut Runtime<App>, row: fn(&Runtime<App>) -> [f32; 4]) {
    snooze(runtime);
    let ([_, shelf, ..], words) = heading(runtime);
    assert!(words.len() > 4, "{words:?}");
    let first = row(runtime);
    take(runtime, first, 5.0, [0.0, shelf - first[1] - 4.0]);
    settle(runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.frame(0.0);
    let there = row(runtime);
    let ([x, y, ..], _) = heading(runtime);
    let painted: Vec<_> = runtime.instances().iter().map(|one| one.rect).collect();
    let ground = painted.iter().position(|rect| {
        let near = |at: usize| (rect[at] - there[at]).abs() < 12.0;
        near(0) && near(1) && rect[2] > 150.0 && rect[3] < 2.0 * there[3]
    });
    let ground = ground.expect("the ground of the row");
    let word = |rect: &[f32; 4]| {
        words.iter().any(|word| {
            let at = [x + word[0], y + word[1], word[2], word[3]];
            rect.iter().zip(at).all(|(is, at)| (is - at).abs() < 0.01)
        })
    };
    let last = painted.iter().rposition(word).expect("the words");
    assert!(
        last < ground,
        "{:?} at {last} is painted after {:?} at {ground}, the row is at {there:?}",
        painted[last],
        painted[ground]
    );
}

#[test]
fn what_goes_back_lies_over_the_shelves_too() {
    let (mut runtime, _folder) = pinned();
    passes_over_the_shelf(&mut runtime, |runtime| rect(runtime, "t30"));
    passes_over_the_shelf(&mut cards(), |runtime| card(runtime, "t30").0);
}

/// The panes take what is let go a little left of them too, and the list lies there.
#[test]
fn a_card_let_go_at_the_right_edge_of_a_shelf_opens_nothing() {
    let mut runtime = cards();
    snooze(&mut runtime);
    let before = order(&runtime);
    let ([_, shelf, ..], _) = heading(&runtime);
    let ([left, top, ..], _) = card(&runtime, "t30");
    let [x, _, wide, _] = list_rect(&runtime);
    let by = [x + wide - 10.0 - left - 40.0, shelf + 8.0 - top - 30.0];
    let at = take(&mut runtime, [left, top, 0.0, 0.0], 30.0, by);
    settle(&mut runtime);
    runtime.pointer_up(at[0], at[1]);
    settle(&mut runtime);
    assert_eq!(order(&runtime), before);
    near(card(&runtime, "t30").0[1], top);
}

/// From one card to the next.
fn card_pitch(runtime: &Runtime<App>) -> f32 {
    card(runtime, "t28").0[1] - card(runtime, "t29").0[1]
}

#[test]
fn the_cards_give_way_to_the_one_on_the_pointer() {
    let mut runtime = cards();
    let ((first, _), high) = (card(&runtime, "t30"), card_pitch(&runtime));
    let top = |runtime: &Runtime<App>, id: &str| card(runtime, id).0[1];
    // Less than half a card: nothing makes room yet.
    let at = take(&mut runtime, first, 30.0, [0.0, high * 0.4]);
    settle(&mut runtime);
    near(top(&runtime, "t29"), first[1] + high);
    // More than that: the next one goes up in 200 ms.
    runtime.pointer_move(at[0], at[1] + high * 0.2);
    runtime.frame(0.0);
    near(top(&runtime, "t29"), first[1] + high);
    frames(&mut runtime, 6);
    between(top(&runtime, "t29"), first[1] + high, first[1]);
    near(top(&runtime, "t28"), first[1] + 2.0 * high);
    frames(&mut runtime, 7);
    near(top(&runtime, "t29"), first[1]);
    // What is kept there for the one on the pointer is not seen.
    let (room, seen) = card(&runtime, "t30");
    near(room[1], first[1] + high);
    near(seen, 0.0);

    // Back before that has gone far: it turns where it is.
    runtime.pointer_move(at[0], at[1]);
    frames(&mut runtime, 5);
    let turned = top(&runtime, "t29");
    between(turned, first[1], first[1] + high);
    runtime.pointer_move(at[0], at[1] + high * 0.2);
    runtime.frame(0.0);
    near(top(&runtime, "t29"), turned);
    settle(&mut runtime);
    near(top(&runtime, "t29"), first[1]);
    // Off the list the row is seen in its old place again.
    let [x, _, wide, _] = list_rect(&runtime);
    runtime.pointer_move(x + wide + 60.0, at[1]);
    settle(&mut runtime);
    near(top(&runtime, "t29"), first[1] + high);
    let (home, seen) = card(&runtime, "t30");
    near(home[1], first[1]);
    near(seen, 0.5);
}

/// The rows that the one on the pointer comes past do not light up, nor show their buttons.
#[test]
fn the_cards_under_the_one_on_the_pointer_are_left_alone() {
    let mut runtime = cards();
    let quiet = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let list = all.find(|one| one.key.as_deref() == Some("threads"));
        list.expect("the list").inert
    };
    let first = card(&runtime, "t30").0;
    assert!(!quiet(&runtime));
    let at = take(&mut runtime, first, 30.0, [0.0, 200.0]);
    settle(&mut runtime);
    assert!(quiet(&runtime));
    runtime.pointer_up(at[0], at[1]);
    settle(&mut runtime);
    assert!(!quiet(&runtime));
}

/// Where the list makes room hangs on the pointer alone: not on the way it came, and nothing goes
/// to and fro while it rests.
#[test]
fn the_room_for_a_card_is_the_same_whichever_way_it_came() {
    let mut runtime = cards();
    let ((first, _), high) = (card(&runtime, "t27"), card_pitch(&runtime));
    let from = take(&mut runtime, first, 30.0, [0.0, -10.0]);
    let from = from[1] + 10.0;
    let x = first[0] + 40.0;
    let at = |runtime: &mut Runtime<App>, by: f32| {
        runtime.pointer_move(x, from + by);
        settle(runtime);
        let once = card(runtime, "t27").0[1];
        // The same place again, and a hair beside it.
        runtime.pointer_move(x + 1.0, from + by);
        settle(runtime);
        near(card(runtime, "t27").0[1], once);
        assert!(
            (once - first[1] - by).abs() <= high / 2.0 + 0.75,
            "{by}: {once}"
        );
        once
    };
    let ways: Vec<f32> = (-11..=11).map(|step| step as f32 * 19.0).collect();
    let down: Vec<f32> = ways.iter().map(|by| at(&mut runtime, *by)).collect();
    let mut up: Vec<f32> = ways.iter().rev().map(|by| at(&mut runtime, *by)).collect();
    up.reverse();
    assert_eq!(down, up);
}

/// One edge is the end of the pinned and the start of the active: the way over it says which.
#[test]
fn a_pinned_card_is_unpinned_a_little_below_the_last_pinned_one() {
    let mut runtime = cards();
    told(&mut runtime, |shell| {
        for id in ["t29", "t30"] {
            pin(shell, id);
        }
    });
    settle(&mut runtime);
    let ((second, _), high) = (card(&runtime, "t29"), card_pitch(&runtime));
    let verb = |runtime: &Runtime<App>| runtime.state.drop_verb();
    let at = take(&mut runtime, second, 30.0, [0.0, high * 0.1]);
    settle(&mut runtime);
    assert_eq!(verb(&runtime), None);
    runtime.pointer_move(at[0], at[1] + high * 0.25);
    settle(&mut runtime);
    assert_eq!(verb(&runtime), Some(Verb::Unpin));
    // It stays so on its way back over the edge, until it is as far above.
    runtime.pointer_move(at[0], at[1]);
    settle(&mut runtime);
    assert_eq!(verb(&runtime), Some(Verb::Unpin));
    runtime.pointer_move(at[0], at[1] - high * 0.45);
    settle(&mut runtime);
    assert_eq!(verb(&runtime), None);
    runtime.pointer_move(at[0], at[1] + high * 0.25);
    settle(&mut runtime);
    let pinned = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        main.view.shell.thread("t29").expect("the thread").pinned
    };
    assert!(pinned(&runtime), "nothing is told before it is let go");
    runtime.pointer_up(at[0], at[1] + high * 0.25);
    settle(&mut runtime);
    near(card(&runtime, "t29").0[1], second[1]);
    let unpin = |runtime: &Runtime<App>, id: &str| {
        let row = format!("/{id}/card/");
        let mut all = runtime.elements().into_iter();
        all.any(|one| one.path.contains(&row) && one.path.ends_with("/unpin"))
    };
    assert!(unpin(&runtime, "t30") && !unpin(&runtime, "t29"));
}

/// The cards of these threads alone.
fn few(ids: &[&str]) -> Runtime<App> {
    let mut runtime = cards();
    told(&mut runtime, |shell| {
        shell.threads.retain(|row| ids.contains(&row.id.as_str()));
    });
    settle(&mut runtime);
    runtime
}

#[test]
fn the_only_pinned_card_goes_to_where_nothing_is_active() {
    let mut runtime = few(&["t30", "t1"]);
    told(&mut runtime, |shell| {
        pin(shell, "t30");
        put(shell, "t1", Section::Settled);
    });
    settle(&mut runtime);
    let first = card(&runtime, "t30").0;
    let at = take(&mut runtime, first, 30.0, [0.0, 10.0]);
    settle(&mut runtime);
    assert_eq!(runtime.state.drop_verb(), None);
    assert!(runtime.find("Drop here").is_some(), "no place for it");
    runtime.pointer_move(at[0], at[1] + first[3]);
    settle(&mut runtime);
    assert_eq!(runtime.state.drop_verb(), Some(Verb::Unpin));
    assert!(runtime.find("Drop here").is_none(), "it is there itself");
}

#[test]
fn the_last_thread_of_a_shelf_can_be_taken_back_there() {
    for (section, shelf, verb) in [
        (Section::Settled, "Settled", Verb::Unsettle),
        (Section::Snoozed, "Snoozed", Verb::Wake),
    ] {
        let mut runtime = few(&["t30", "t29", "t28", "t1"]);
        told(&mut runtime, |shell| {
            put(shell, "t1", section);
            // Below the snoozed ones stand the settled.
            if section == Section::Snoozed {
                let mut row = shell.threads[2].as_ref().clone();
                "t2".clone_into(&mut row.id);
                row.section = Section::Settled;
                shell.threads.push(Arc::new(row));
            }
        });
        settle(&mut runtime);
        runtime.click(shelf);
        settle(&mut runtime);
        let (home, onto) = (card(&runtime, "t1").0, card(&runtime, "t29").0);
        let at = take(&mut runtime, home, 14.0, [0.0, onto[1] - home[1]]);
        settle(&mut runtime);
        assert_eq!(runtime.state.drop_verb(), Some(verb));
        let headed = |runtime: &Runtime<App>| {
            let mut all = runtime.elements().into_iter();
            all.any(|one| one.path.contains(&format!("/{shelf}-line")) && !one.exiting)
        };
        assert!(headed(&runtime), "{shelf} is gone");
        runtime.pointer_move(at[0], home[1] + 14.0);
        settle(&mut runtime);
        assert!(!runtime.state.makes_room(), "{shelf}: not at home");
        near(card(&runtime, "t1").0[1], home[1]);
    }
}

/// The last one, above the card, is settled or pinned under the drag: the card stays below the
/// others.
#[test]
fn a_card_at_the_end_stays_there_when_the_last_thread_leaves() {
    for pins in [false, true] {
        let mut runtime = few(&["t30", "t29", "t28", "t27"]);
        let (first, last) = (card(&runtime, "t30").0, card(&runtime, "t27").0);
        let at = take(&mut runtime, first, 30.0, [0.0, last[1] - first[1]]);
        settle(&mut runtime);
        told(&mut runtime, |shell| match pins {
            true => pin(shell, "t27"),
            false => put(shell, "t27", Section::Settled),
        });
        settle(&mut runtime);
        runtime.pointer_up(at[0], at[1]);
        settle(&mut runtime);
        let tops = ["t29", "t28", "t30"].map(|id| card(&runtime, id).0[1]);
        assert!(tops.is_sorted(), "pinned {pins}: {tops:?}");
    }
}

/// What is told is what was shown, also when another thread came meanwhile.
#[test]
fn a_thread_that_comes_under_a_drag_does_not_change_where_the_card_goes() {
    let mut runtime = few(&["t30", "t29", "t28", "t27"]);
    let (first, last) = (card(&runtime, "t30").0, card(&runtime, "t27").0);
    let at = take(&mut runtime, first, 30.0, [0.0, last[1] - first[1]]);
    settle(&mut runtime);
    told(&mut runtime, |shell| {
        let mut row = shell.threads[0].as_ref().clone();
        "t31".clone_into(&mut row.id);
        shell.threads.insert(0, Arc::new(row));
    });
    settle(&mut runtime);
    let tops = |runtime: &Runtime<App>| {
        ["t31", "t29", "t28", "t27", "t30"].map(|id| card(runtime, id).0[1])
    };
    let shown = tops(&runtime);
    assert!(shown.is_sorted(), "{shown:?}");
    runtime.pointer_up(at[0], at[1]);
    settle(&mut runtime);
    assert_eq!(tops(&runtime), shown);
}

/// While it is held a thread is drawn in the group it would join, which its heading counts.
#[test]
fn a_card_over_a_group_is_shown_in_it_before_it_is_let_go() {
    let mut runtime = scene("thread-groups");
    let said = |runtime: &Runtime<App>| {
        let all = runtime.elements().into_iter();
        let mut names = all.filter_map(|one| one.accessible_name);
        names.any(|name| name.starts_with("Lamps, 3"))
    };
    assert!(!said(&runtime));
    let ((from, _), (onto, _)) = (card(&runtime, "t4"), card(&runtime, "t3"));
    let middle = |of: [f32; 4]| of[1] + of[3] / 2.0;
    take(
        &mut runtime,
        from,
        from[3] / 2.0,
        [0.0, middle(onto) - middle(from)],
    );
    settle(&mut runtime);
    assert!(said(&runtime));
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!said(&runtime));
    near(card(&runtime, "t4").0[1], from[1]);
}

#[test]
fn a_card_let_go_glides_from_the_pointer_to_its_place() {
    let mut runtime = cards();
    let (first, _) = card(&runtime, "t30");
    let high = card(&runtime, "t28").0[1] - card(&runtime, "t29").0[1];
    // Onto the lower half of the second card.
    let at = take(&mut runtime, first, 30.0, [25.0, high + 20.0]);
    settle(&mut runtime);
    runtime.pointer_up(at[0], at[1]);
    runtime.frame(0.0);
    let (there, opacity) = card(&runtime, "t30");
    near(there[0], first[0] + 25.0);
    near(there[1], first[1] + high + 20.0);
    near(opacity, 1.0);
    // The others are where they were all along.
    near(card(&runtime, "t29").0[1], first[1]);
    frames(&mut runtime, 4);
    between(
        card(&runtime, "t30").0[1],
        first[1] + high + 20.0,
        first[1] + high,
    );
    near(card(&runtime, "t29").0[1], first[1]);
    frames(&mut runtime, 6);
    near(card(&runtime, "t30").0[1], first[1] + high);
    near(card(&runtime, "t30").0[0], first[0]);
    near(card(&runtime, "t29").0[1], first[1]);
}

#[test]
fn escape_takes_a_card_back() {
    let mut runtime = cards();
    let (first, _) = card(&runtime, "t30");
    take(&mut runtime, first, 30.0, [0.0, 120.0]);
    settle(&mut runtime);
    runtime.key(KeyEvent::from(Key::Escape));
    runtime.frame(0.0);
    near(card(&runtime, "t30").0[1], first[1] + 120.0);
    frames(&mut runtime, 4);
    between(card(&runtime, "t30").0[1], first[1] + 120.0, first[1]);
    frames(&mut runtime, 6);
    near(card(&runtime, "t30").0[1], first[1]);
}

#[test]
fn a_card_held_at_the_edge_scrolls_the_list() {
    let mut runtime = cards();
    let (first, _) = card(&runtime, "t30");
    let [_, top, _, high] = list_rect(&runtime);
    let (further, pitch) = (card(&runtime, "t22").0[1], card_pitch(&runtime));
    take(
        &mut runtime,
        first,
        30.0,
        [0.0, top + high - 4.0 - first[1] - 30.0],
    );
    frames(&mut runtime, 60);
    // At most 600 a second, and it went up by one place besides.
    let scrolled = further - pitch - card(&runtime, "t22").0[1];
    assert!((200.0..=620.0).contains(&scrolled), "{scrolled}");
    // The room for it is under it all the way.
    let (room, seen) = card(&runtime, "t30");
    near(seen, 0.0);
    let held = top + high - 4.0 - 30.0;
    assert!(
        (room[1] - held).abs() <= pitch / 2.0 + 10.0,
        "{room:?}, held at {held}"
    );
}

#[test]
fn with_reduced_motion_a_drag_moves_nothing_by_itself() {
    let (mut runtime, _folder) = pinned();
    runtime.set_system_reduced_motion(true);
    settle(&mut runtime);
    let (high, first) = (pitch(&runtime), rect(&runtime, "t30"));
    let at = take(&mut runtime, first, 5.0, [0.0, high]);
    runtime.frame(0.0);
    near(rect(&runtime, "t29")[1], first[1]);
    runtime.pointer_up(at[0], at[1]);
    runtime.frame(0.0);
    near(rect(&runtime, "t30")[1], first[1] + high);
}

/// While a row is on the pointer a server may put the others in another order: that is there at
/// once, and the place that is kept for the row stays under it.
#[test]
fn news_under_a_drag_land_at_once() {
    let (mut runtime, _folder) = pinned();
    let (high, first) = (pitch(&runtime), rect(&runtime, "t30"));
    take(&mut runtime, first, 5.0, [0.0, high]);
    settle(&mut runtime);
    told(&mut runtime, |shell| {
        // By a key it comes before those that have none.
        let row = shell.threads.iter_mut().find(|row| row.id == "t27");
        Arc::make_mut(row.expect("the thread")).pin_key = Some("a".to_owned());
    });
    runtime.frame(0.0);
    let there = names(&runtime);
    let tops = ["t27", "t29", "t28"].map(|id| rect(&runtime, id)[1]);
    settle(&mut runtime);
    assert_eq!(names(&runtime), there);
    assert_eq!(["t27", "t29", "t28"].map(|id| rect(&runtime, id)[1]), tops);
    assert!(tops[0] < tops[1] && tops[1] < tops[2], "{tops:?}");
}

/// A group goes with its rows, on a ground on which it can be read.
#[test]
fn a_group_let_go_in_the_cards_glides_with_its_rows() {
    let mut runtime = scene("thread-groups");
    // The heading's row in the list has the same key, and stands still.
    let group = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let own = |one: &rune::ElementInfo| {
            let key = one.key.as_deref() == Some("group-active-g-lamps");
            !one.exiting && one.role == "button" && key
        };
        all.find(own).expect("the heading").rect
    };
    let below = group(&runtime)[1];
    let elements = runtime.elements();
    let rows = { elements.iter() }.filter(|one| one.path.ends_with("/card") && one.rect[1] > below);
    let lead = rows.min_by(|a, b| a.rect[1].total_cmp(&b.rect[1]));
    let path = lead
        .expect("a row")
        .path
        .trim_end_matches("/card")
        .to_owned();
    let lead = path.rsplit('/').next().expect("its key").to_owned();
    let tops = |runtime: &Runtime<App>| (group(runtime), card(runtime, &lead).0);
    let (heading, row) = tops(&runtime);
    let at = take(&mut runtime, heading, 10.0, [15.0, 190.0]);
    settle(&mut runtime);
    runtime.pointer_up(at[0], at[1]);
    runtime.frame(0.0);
    let (carried, with) = tops(&runtime);
    near(carried[1], heading[1] + 190.0);
    near(with[1] - carried[1], row[1] - heading[1]);
    settle(&mut runtime);
    let (after, beside) = tops(&runtime);
    assert!(
        after[1] > heading[1] + 20.0 && after[1] < carried[1],
        "{after:?}"
    );
    near(after[0], heading[0]);
    near(beside[1] - after[1], row[1] - heading[1]);
}
