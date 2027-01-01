//! Getting around in a long thread: the way to its end, from one message to the next, the overview
//! at the side, and find in the thread.

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::scenes::NOW;
use talia_native::{SIZE, host_with};
use talia_native_client::navigate::{FIND, FIND_STREAM};
use talia_native_client::timeline::Row;
use talia_native_client::{Action, Call, Event, Follow, News, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// ⌘ on a Mac and Ctrl elsewhere, with a letter.
pub(crate) fn command(letter: char) -> KeyEvent {
    let mac = cfg!(target_os = "macos");
    KeyEvent {
        key: Key::Text(letter.to_string()),
        mods: Mods {
            cmd: true,
            ctrl: !mac,
            logo: mac,
            ..Mods::default()
        },
    }
}

fn typed(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    settle(runtime);
}

fn finds(runtime: &Runtime<App>) -> Vec<(u64, Call)> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == FIND => Some((*number, call.clone())),
        _ => None,
    });
    asked.collect()
}

/// Lets the time pass for which the find field rests.
fn rest(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        app.main_mut()
            .expect("the main screen")
            .find_tick(NOW + 500);
    });
    settle(runtime);
}

fn answer(runtime: &mut Runtime<App>, number: u64, answer: Result<Value, Refusal>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    runtime.update(|_, _| ());
    settle(runtime);
}

fn found(total: u64, index: u64, entry: &str, listed: &[(&str, u64, u64)]) -> Value {
    let listed: Vec<Value> = (listed.iter())
        .map(|(entry, start, count)| {
            json!({"entryId": entry, "runId": null, "startIndex": start, "count": count})
        })
        .collect();
    json!({"snapshotSequence": 1, "totalMatches": total, "activeIndex": index,
        "match": {"entryId": entry, "runId": null, "occurrence": 0}, "navigation": listed})
}

fn count(runtime: &Runtime<App>) -> String {
    let find = main_of(runtime)
        .navigate
        .find
        .as_ref()
        .expect("find is open");
    find.label()
}

fn there(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

/// A press of the pointer. `Runtime::click` first lands every motion there is, which takes a
/// conversation that was scrolled up back to its end.
pub(crate) fn press(runtime: &mut Runtime<App>, key: &str) {
    // What the last layout told of the rows is drawn first.
    settle(runtime);
    let found =
        (runtime.elements().into_iter()).find(|element| element.key.as_deref() == Some(key));
    let Some(element) = found else {
        panic!("no {key}");
    };
    let [x, y, width, height] = element.rect;
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    runtime.pointer_move(x, y);
    settle(runtime);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(runtime);
}

#[test]
fn the_button_to_the_end_shows_only_away_from_it_and_leads_there_at_once() {
    let mut runtime = scene("turns");
    assert!(!there(&runtime, "to-end"));
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.go_to_turn(0);
        talia_native::navigate_view::show(main, tx);
    });
    settle(&mut runtime);
    assert!(there(&runtime, "ask-0"), "the first message is in sight");
    assert!(there(&runtime, "to-end"));
    press(&mut runtime, "to-end");
    for _ in 0..600 {
        runtime.frame(FRAME);
    }
    assert!(there(&runtime, "answer-39"), "the end is in sight");
    assert!(!there(&runtime, "to-end"));
}

#[test]
fn the_turns_are_stepped_through_and_the_overview_jumps() {
    let mut runtime = scene("turns");
    let turns = main_of(&runtime).navigate.turns.len();
    assert_eq!(turns, 40);
    // At the end there is no next one.
    assert_eq!(main_of(&runtime).turn_beside(true), None);
    let before = main_of(&runtime).current_turn().expect("a turn is read");
    press(&mut runtime, "overview-previous");
    assert_eq!(main_of(&runtime).current_turn(), Some(before - 1));
    press(&mut runtime, "overview-previous");
    assert_eq!(main_of(&runtime).current_turn(), Some(before - 2));
    press(&mut runtime, "overview-next");
    assert_eq!(main_of(&runtime).current_turn(), Some(before - 1));
    // The top of the rail is the first message.
    let rail = (runtime.elements().into_iter())
        .find(|element| element.key.as_deref() == Some("overview-rail"))
        .expect("the overview");
    let [x, y, ..] = rail.rect;
    runtime.pointer_move(x + 2.0, y + 1.0);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).navigate.hover, Some(0));
    let shown: Vec<String> = (runtime.elements().into_iter())
        .filter_map(|element| element.accessible_name)
        .collect();
    assert!(there(&runtime, "overview-card"), "{shown:?}");
    runtime.pointer_down(x + 2.0, y + 1.0);
    runtime.pointer_up(x + 2.0, y + 1.0);
    settle(&mut runtime);
    assert!(there(&runtime, "ask-0"));
    assert_eq!(main_of(&runtime).current_turn(), Some(0));
    assert_eq!(main_of(&runtime).turn_beside(false), None);
}

#[test]
fn the_way_to_an_earlier_turn_is_dimmed_once_at_the_first_one() {
    let mut runtime = scene("turns");
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.go_to_turn(0);
        talia_native::navigate_view::show(main, tx);
    });
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).turn_beside(false), None);
    let rail = (runtime.elements().into_iter())
        .find(|element| element.key.as_deref() == Some("overview-rail"))
        .expect("the overview");
    let [x, y, ..] = rail.rect;
    runtime.pointer_move(x + 2.0, y + 1.0);
    settle(&mut runtime);
    crate::dimmed_once(&runtime, "overview-previous");
    let next = (runtime.elements().into_iter())
        .find(|element| element.key.as_deref() == Some("overview-next"))
        .expect("the way on");
    assert_eq!(next.opacity * next.layer_opacity, 1.0);
}

#[test]
fn rows_that_come_into_sight_within_a_turn_ask_for_no_view_and_another_turn_does() {
    let mut runtime = scene("turns");
    let main = runtime.state.main_mut().expect("the main screen");
    let (at, next) = (main.navigate.turns[10], main.navigate.turns[11]);
    assert_eq!(next - at, 2, "a message and its answer");
    let answer = at + 1;
    main.sees_rows(answer..next + 1);
    // The answer of the turn that is read comes into sight.
    assert!(!main.sees_rows(answer..next + 2));
    assert_eq!(main.navigate.seen, answer..next + 2);
    assert!(main.sees_rows(answer..next + 3), "the turn after it");
    assert!(main.sees_rows(next..next + 3), "the one before has left");
    assert!(!main.sees_rows(next..next + 3), "the same rows");
}

/// Everything in the window, without where it is. Which rows are laid in above and below it is the
/// list's own matter.
fn drawn_as(runtime: &Runtime<App>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|one| {
            let [_, top, _, height] = one.rect;
            !one.exiting && top < SIZE.1 && top + height > 0.0
        })
        .map(|one| {
            let said = (one.path, one.text, one.label, one.disabled);
            format!("{said:?} {:?} {:?}", one.fill, one.text_color)
        })
        .collect()
}

#[test]
fn a_scrolled_thread_shows_what_a_new_view_of_it_shows() {
    let mut runtime = scene("turns");
    let mut first = usize::MAX;
    for _ in 0..12 {
        runtime.wheel(600.0, 400.0, 170.0);
        for _ in 0..90 {
            runtime.frame(FRAME);
        }
        first = first.min(main_of(&runtime).navigate.seen.start);
        let shown = drawn_as(&runtime);
        runtime.update(|_, _| {});
        runtime.frame(FRAME);
        let anew = drawn_as(&runtime);
        let other = shown.iter().zip(&anew).find(|(one, two)| one != two);
        assert!(other.is_none(), "from row {first}: {other:?}");
        assert_eq!(shown.len(), anew.len(), "from row {first}");
    }
    let last = main_of(&runtime).navigate.turns[39];
    assert!(first + 4 < last, "it went over several turns: {first}");
}

#[test]
fn find_opens_a_long_message_and_an_answered_question_where_its_hit_is() {
    let mut runtime = scene("thread-find-folded");
    // With one line for a finished turn an answered question is in sight.
    assert!(there(&runtime, "asked"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.keep_preference("oneFoldPerTurn", false.into());
    });
    settle(&mut runtime);
    let labelled = |runtime: &Runtime<App>, label: &str| {
        (runtime.elements().into_iter()).any(|one| one.label.as_deref() == Some(label))
    };
    assert!(labelled(&runtime, "Show full message"));
    assert!(!there(&runtime, "asked"), "folded under its turn");
    runtime.key(command('f'));
    settle(&mut runtime);
    typed(&mut runtime, "lantern");
    rest(&mut runtime);
    let listed = [("ask", 0, 1), ("asked", 1, 2)];
    let number = finds(&runtime)[0].0;
    answer(&mut runtime, number, Ok(found(3, 0, "ask", &listed)));
    assert!(labelled(&runtime, "Show less"), "the message is whole");
    assert!(there(&runtime, "thread-find-hit"));
    press(&mut runtime, "thread-find-next");
    assert!(there(&runtime, "asked"));
    assert!(
        there(&runtime, "thread-find-hit"),
        "the card shows its answers"
    );
}

#[test]
fn find_asks_once_the_field_rests_and_steps_through_the_hits() {
    let mut runtime = scene("turns");
    runtime.key(command('f'));
    settle(&mut runtime);
    assert!(there(&runtime, "thread-find"));
    typed(&mut runtime, "lamp");
    assert_eq!(finds(&runtime).len(), 0);
    assert_eq!(count(&runtime), "Searching…");
    rest(&mut runtime);
    let asked = finds(&runtime);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        follows(&runtime).len(),
        0,
        "an older server has no such stream"
    );
    let payload = &asked[0].1.payload;
    assert_eq!(payload["threadId"], "t1");
    assert_eq!(payload["query"], "lamp");
    assert!(payload["start"]["entryId"].is_string(), "{payload}");
    let listed = [("answer-0", 0, 1), ("answer-1", 1, 1), ("answer-39", 2, 1)];
    answer(
        &mut runtime,
        asked[0].0,
        Ok(found(3, 1, "answer-1", &listed)),
    );
    assert_eq!(count(&runtime), "2/3");
    assert!(there(&runtime, "answer-1"), "the hit is in sight");
    assert!(there(&runtime, "thread-find-hit"), "its words are marked");
    // A listed hit needs no request.
    press(&mut runtime, "thread-find-next");
    assert_eq!(count(&runtime), "3/3");
    assert!(there(&runtime, "answer-39"));
    // Return in the field goes on, round to the first.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(count(&runtime), "1/3");
    assert!(there(&runtime, "answer-0"));
    assert_eq!(finds(&runtime).len(), 1);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(!there(&runtime, "thread-find"));
}

#[test]
fn find_loads_older_turns_until_the_hit_is_there() {
    let mut runtime = scene("turns-older");
    runtime.key(command('f'));
    settle(&mut runtime);
    typed(&mut runtime, "harbour");
    rest(&mut runtime);
    let asked = finds(&runtime);
    answer(
        &mut runtime,
        asked[0].0,
        Ok(found(1, 0, "before-all", &[("before-all", 0, 1)])),
    );
    let loads = (actions(&runtime).iter())
        .filter(|action| matches!(action, Action::LoadOlder))
        .count();
    assert!(loads >= 1, "the older turns are asked for");
    assert_eq!(count(&runtime), "1/1");
}

/// The scene with a server that sends the first hit ahead of the count.
fn counts_later(name: &'static str) -> Runtime<App> {
    let mut runtime = scene(name);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(
            &json!({"threadFind": true, "threadFindProgressive": true, "settings": {}}),
        );
    });
    runtime.key(command('f'));
    settle(&mut runtime);
    typed(&mut runtime, "lamp");
    rest(&mut runtime);
    runtime
}

pub(crate) fn follows(runtime: &Runtime<App>) -> Vec<(u64, Follow)> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Follow { number, follow } if follow.method == FIND_STREAM => {
            Some((*number, follow.clone()))
        }
        _ => None,
    });
    asked.collect()
}

pub(crate) fn given_up(runtime: &Runtime<App>, number: u64) -> bool {
    (actions(runtime).iter())
        .any(|action| matches!(action, Action::Unfollow { number: one } if *one == number))
}

fn hear(runtime: &mut Runtime<App>, number: u64, news: News) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Streamed { number, news });
    runtime.update(|_, _| ());
    settle(runtime);
}

/// What the server says of the first hit before it has counted.
fn first(entry: &str) -> News {
    News::Values(vec![
        json!({"complete": false, "snapshotSequence": 1, "totalMatches": 1,
        "activeIndex": 0, "match": {"entryId": entry, "runId": null, "occurrence": 0}}),
    ])
}

/// The reader goes to another turn.
fn leave_for(runtime: &mut Runtime<App>, turn: usize) {
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.go_to_turn(turn);
        talia_native::navigate_view::show(main, tx);
    });
    settle(runtime);
}

fn shown_row(runtime: &Runtime<App>) -> Option<String> {
    let find = main_of(runtime).navigate.find.as_ref();
    find.and_then(|find| find.row.clone())
}

#[test]
fn the_first_hit_is_gone_to_before_the_count_and_only_once() {
    let mut runtime = counts_later("turns");
    assert_eq!(finds(&runtime).len(), 0, "asked once, as a stream");
    let asked = follows(&runtime);
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].1.payload["query"], "lamp");
    let number = asked[0].0;
    hear(&mut runtime, number, first("answer-1"));
    assert!(there(&runtime, "answer-1"), "the hit is in sight");
    assert!(there(&runtime, "thread-find-hit"), "its words are marked");
    assert_eq!(
        count(&runtime),
        "Counting…",
        "no number before there is one"
    );
    // The reader goes on while the server counts.
    leave_for(&mut runtime, 30);
    assert!(!there(&runtime, "answer-1"));
    // The connection broke, and the server is asked anew.
    hear(&mut runtime, number, News::Again);
    hear(&mut runtime, number, first("answer-1"));
    assert!(!there(&runtime, "answer-1"), "not back to the same hit");
    let listed = [("answer-0", 0, 1), ("answer-1", 1, 1), ("answer-39", 2, 1)];
    let whole = News::Values(vec![found(3, 1, "answer-1", &listed)]);
    hear(&mut runtime, number, whole);
    hear(&mut runtime, number, News::Ended(None));
    assert_eq!(count(&runtime), "2/3");
    assert!(!there(&runtime, "answer-1"), "the count moves nothing");
    // The keyboard is still in the field.
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(count(&runtime), "3/3");
    assert!(there(&runtime, "answer-39"));
    assert_eq!(follows(&runtime).len(), 1);
}

#[test]
fn steps_before_the_count_are_gone_once_it_is_there() {
    let mut runtime = counts_later("turns");
    let number = follows(&runtime)[0].0;
    hear(&mut runtime, number, first("answer-1"));
    press(&mut runtime, "thread-find-next");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    press(&mut runtime, "thread-find-previous");
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert_eq!(shown_row(&runtime).as_deref(), Some("answer-1"));
    assert_eq!(follows(&runtime).len(), 1, "a step does not ask anew");
    let listed = [("answer-1", 0, 1), ("answer-3", 1, 1), ("answer-39", 2, 1)];
    let whole = News::Values(vec![found(3, 0, "answer-1", &listed)]);
    hear(&mut runtime, number, whole);
    assert_eq!(count(&runtime), "3/3");
    assert_eq!(shown_row(&runtime).as_deref(), Some("answer-39"));
}

#[test]
fn a_step_to_a_hit_that_the_count_does_not_list_is_asked_for() {
    let mut runtime = counts_later("turns");
    let number = follows(&runtime)[0].0;
    hear(&mut runtime, number, first("answer-1"));
    press(&mut runtime, "thread-find-previous");
    let whole = News::Values(vec![found(90, 0, "answer-1", &[("answer-1", 0, 1)])]);
    hear(&mut runtime, number, whole);
    let asked = follows(&runtime);
    assert_eq!(asked.len(), 2);
    let payload = &asked[1].1.payload;
    assert_eq!(payload["start"]["entryId"], "answer-1");
    assert_eq!(payload["offset"], -1);
    let there = News::Values(vec![found(90, 89, "answer-39", &[("answer-39", 89, 1)])]);
    hear(&mut runtime, asked[1].0, there);
    assert_eq!(count(&runtime), "90/90");
    assert_eq!(shown_row(&runtime).as_deref(), Some("answer-39"));
}

#[test]
fn typing_on_gives_the_old_search_up_and_nothing_of_it_is_shown() {
    let mut runtime = counts_later("turns");
    let number = follows(&runtime)[0].0;
    typed(&mut runtime, "s");
    assert!(given_up(&runtime, number), "the server may stop");
    hear(&mut runtime, number, first("answer-1"));
    assert_eq!(shown_row(&runtime), None);
    assert_eq!(count(&runtime), "Searching…");
    rest(&mut runtime);
    let asked = follows(&runtime);
    assert_eq!(asked[1].1.payload["query"], "lamps");
    // Between the hit and the count too.
    hear(&mut runtime, asked[1].0, first("answer-1"));
    typed(&mut runtime, "x");
    assert!(given_up(&runtime, asked[1].0));
    assert_eq!(count(&runtime), "Searching…");
    // And with the bar closed.
    rest(&mut runtime);
    let last = follows(&runtime)[2].0;
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(given_up(&runtime, last));
}

#[test]
fn a_search_that_ends_without_its_count_has_failed() {
    let mut runtime = counts_later("turns");
    let number = follows(&runtime)[0].0;
    hear(&mut runtime, number, first("answer-1"));
    let why = Refusal {
        tag: "OrchestrationV2SearchThreadError".to_owned(),
        text: "no".to_owned(),
    };
    hear(&mut runtime, number, News::Ended(Some(why)));
    assert_eq!(count(&runtime), "Search failed");
    press(&mut runtime, "thread-find-retry");
    assert_eq!(follows(&runtime).len(), 2);
}

#[test]
fn a_thread_that_grows_is_counted_anew_without_a_move_or_a_number_that_goes() {
    let mut runtime = counts_later("turns-older");
    let number = follows(&runtime)[0].0;
    hear(&mut runtime, number, first("answer-1"));
    // More comes while the server counts: that count is waited for.
    older_page(&mut runtime, &["earlier"]);
    assert_eq!(follows(&runtime).len(), 1);
    let whole = |total| News::Values(vec![found(total, 0, "answer-1", &[("answer-1", 0, 1)])]);
    hear(&mut runtime, number, whole(1));
    hear(&mut runtime, number, News::Ended(None));
    leave_for(&mut runtime, 30);
    for after in [500, 1_000] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.find_tick(NOW + after);
        });
        settle(&mut runtime);
    }
    let asked = follows(&runtime);
    assert_eq!(asked.len(), 2);
    hear(&mut runtime, asked[1].0, first("answer-1"));
    assert_eq!(
        count(&runtime),
        "1/1",
        "the old number stays until the new one"
    );
    hear(&mut runtime, asked[1].0, whole(2));
    assert_eq!(count(&runtime), "1/2");
    assert!(!there(&runtime, "answer-1"), "nothing has moved");
}

/// A page of older turns arrives: more messages before those that were there.
fn older_page(runtime: &mut Runtime<App>, ids: &[&str]) {
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let mut thread = view.thread.as_deref().expect("a thread").clone();
        let mut items: Vec<_> = (ids.iter())
            .map(|id| {
                let mut new = (*thread.items[0]).clone();
                new.id = (*id).to_owned();
                new.message = Some((*id).to_owned());
                std::sync::Arc::new(new)
            })
            .collect();
        items.extend(thread.items.iter().cloned());
        thread.items = items.into();
        view.thread = Some(std::sync::Arc::new(thread));
        main.show_at_once(view);
    });
    settle(runtime);
}

#[test]
fn find_still_goes_to_a_hit_that_is_several_pages_back() {
    let mut runtime = scene("turns-older");
    runtime.key(command('f'));
    settle(&mut runtime);
    typed(&mut runtime, "harbour");
    rest(&mut runtime);
    let hit = || found(1, 0, "far-back", &[("far-back", 0, 1)]);
    let asked = finds(&runtime);
    answer(&mut runtime, asked[0].0, Ok(hit()));
    // A page without the hit: what is shown is searched again, after a rest and unseen.
    older_page(&mut runtime, &["earlier"]);
    for after in [500, 1_000] {
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the main screen");
            main.find_tick(NOW + after);
        });
        settle(&mut runtime);
    }
    let asked = finds(&runtime);
    assert_eq!(asked.len(), 2, "the shown find is asked again");
    answer(&mut runtime, asked[1].0, Ok(hit()));
    older_page(&mut runtime, &["far-back"]);
    let find = main_of(&runtime).navigate.find.as_ref();
    let row = find.and_then(|find| find.row.clone());
    assert_eq!(row.as_deref(), Some("far-back"), "the hit is gone to");
}

#[test]
fn other_words_stop_the_way_to_a_hit_several_pages_back() {
    let mut runtime = scene("turns-older");
    runtime.key(command('f'));
    settle(&mut runtime);
    typed(&mut runtime, "harbour");
    rest(&mut runtime);
    let asked = finds(&runtime);
    let far = found(1, 0, "far-back", &[("far-back", 0, 1)]);
    answer(&mut runtime, asked[0].0, Ok(far));
    older_page(&mut runtime, &["earlier"]);
    typed(&mut runtime, " light");
    // The page with the hit of the old words.
    older_page(&mut runtime, &["far-back"]);
    let find = main_of(&runtime).navigate.find.as_ref();
    assert_eq!(find.and_then(|find| find.row.clone()), None);
}

#[test]
fn a_search_that_fails_says_so_and_is_tried_again() {
    let mut runtime = scene("turns");
    runtime.key(command('f'));
    settle(&mut runtime);
    typed(&mut runtime, "lamp");
    rest(&mut runtime);
    let asked = finds(&runtime);
    let refused = Refusal {
        tag: "OrchestrationV2SearchThreadError".to_owned(),
        text: "no".to_owned(),
    };
    answer(&mut runtime, asked[0].0, Err(refused));
    assert_eq!(count(&runtime), "Search failed");
    press(&mut runtime, "thread-find-retry");
    assert_eq!(finds(&runtime).len(), 2);
    let asked = finds(&runtime);
    answer(&mut runtime, asked[1].0, Ok(found(0, 0, "answer-1", &[])));
    assert_eq!(count(&runtime), "0/0");
}

#[test]
fn an_approval_that_waits_is_named_on_the_way_to_it() {
    let mut runtime = scene("turns");
    // Elsewhere the pill asks it, wherever one has scrolled to.
    crate::asks_on_cards(&mut runtime);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        let mut view = main.view.clone();
        let thread = view.thread.as_mut().expect("a thread");
        let mut thread_view = (**thread).clone();
        let mut items = thread_view.items.to_vec();
        items.push(talia_native::navigate_scenes::waiting());
        thread_view.items = items.into();
        *thread = std::sync::Arc::new(thread_view);
        main.show_at_once(view);
        main.go_to_turn(0);
    });
    settle(&mut runtime);
    runtime.update(|app, tx| {
        talia_native::navigate_view::show(app.main_mut().expect("the main screen"), tx);
    });
    settle(&mut runtime);
    let button = (runtime.elements().into_iter())
        .find(|element| element.key.as_deref() == Some("to-end"))
        .expect("the button");
    assert_eq!(button.accessible_name.as_deref(), Some("Approval waiting"));
}

#[test]
fn a_find_in_a_turn_that_is_not_loaded_loads_it_from_the_real_server() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (server, session, link) = tokio.block_on(async {
        let server = Server::start(&home, 0).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (server, session, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    settle(&mut runtime);
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    // A first page holds ten messages of the user: the first of thirteen is not on it.
    let mut words = vec!["Is the pelican awake?".to_owned()];
    words.extend((2..=13).map(|turn| format!("turn number {turn}")));
    for said in &words {
        runtime.click("message");
        settle(&mut runtime);
        enter(&mut runtime, said);
        let echo = format!("You said: {said}");
        until(&mut runtime, "an answer", |runtime| {
            crate::server::has_answer(runtime, &echo)
        });
        until(&mut runtime, "the end of the turn", |runtime| {
            !runtime.state.main().is_some_and(|main| main.is_running())
        });
    }
    drop(runtime);

    // Another computer, which has none of it kept: it gets the last page only.
    let link = tokio.block_on(server.new_pairing_url(&session));
    let host = host_with(Store::in_home(&home.path().join("other")), now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    runtime.click("link");
    settle(&mut runtime);
    enter(&mut runtime, &link);
    until(&mut runtime, "the thread on another computer", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some() && main.finds(None))
    });
    let loaded = |runtime: &Runtime<App>| {
        let thread = runtime.state.main().and_then(|main| main.thread());
        let mut items = thread.into_iter().flat_map(|thread| thread.items.iter());
        items.any(|item| format!("{:?}", item.kind).contains("pelican"))
    };
    assert!(!loaded(&runtime), "the first turn is older than the page");
    runtime.key(command('f'));
    runtime.frame(FRAME);
    typed(&mut runtime, "pelican");
    until(&mut runtime, "the hit in the loaded turn", |runtime| {
        let find = runtime
            .state
            .main()
            .and_then(|main| main.navigate.find.as_ref());
        loaded(runtime) && find.is_some_and(|find| find.row.is_some())
    });
    // The server sends the first hit ahead of the count.
    until(&mut runtime, "the count", |runtime| {
        count(runtime) != "Counting…"
    });
    // The message and its echo.
    let label = count(&runtime);
    assert!(label.ends_with("/2"), "{label}");
    until(&mut runtime, "the hit in sight", |runtime| {
        let main = runtime.state.main().expect("the main screen");
        let row = main
            .navigate
            .find
            .as_ref()
            .and_then(|find| find.row.clone());
        row.is_some_and(|row| runtime.find(&row).is_some())
    });
    let first = main_of(&runtime).rows.iter().any(|entry| {
        matches!(&entry.row, Row::Item(item) if format!("{:?}", item.kind).contains("pelican"))
    });
    assert!(first, "the older turn is in the rows");
    drop(runtime);
    tokio.block_on(server.kill());
}

#[test]
fn beside_another_pane_each_keeps_its_own_place_and_find() {
    let mut runtime = scene("turns");
    let mods = command('f').mods;
    runtime.key(KeyEvent {
        key: Key::Command('\\'),
        mods,
    });
    settle(&mut runtime);
    let [left, right] = main_of(&runtime).panes()[..] else {
        panic!("two panes");
    };
    let place = |runtime: &Runtime<App>, pane| {
        let pane = main_of(runtime).pane_ref(pane).expect("a pane");
        format!("pane:{}/", pane.place())
    };
    let path = |runtime: &Runtime<App>, pane, key: &str| {
        let inside = place(runtime, pane);
        let elements = runtime.elements().into_iter();
        let mut found = elements.filter(|one| one.key.as_deref() == Some(key));
        found.find(|one| one.path.contains(&inside))
    };
    let message = path(&runtime, left, "message").expect("the field on the left");
    runtime.click(&message.path);
    settle(&mut runtime);
    assert_eq!(main_of(&runtime).pane(), left);
    runtime.key(command('f'));
    settle(&mut runtime);
    assert!(path(&runtime, right, "thread-find").is_none());
    let bar = path(&runtime, left, "thread-find").expect("find on the left");
    let panel = path(&runtime, left, "panel").expect("the left conversation");
    let [x, y, width, height] = bar.rect;
    let [left_x, top, left_width, tall] = panel.rect;
    assert!(width > 0.0 && height > 0.0, "it is drawn: {:?}", bar.rect);
    assert!(
        x >= left_x && x + width <= left_x + left_width && y >= top && y < top + tall / 2.0,
        "{:?} in {:?}",
        bar.rect,
        panel.rect
    );
    let overview = path(&runtime, left, "overview").expect("the overview on the left");
    assert!(
        overview.rect[3] > 0.0 && overview.rect[0] >= left_x,
        "{:?}",
        overview.rect
    );
    typed(&mut runtime, "lamp");
    rest(&mut runtime);
    assert_eq!(finds(&runtime).len(), 1);
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    runtime.update(|app, tx| {
        let main = app.main_mut().expect("the main screen");
        main.go_to_turn(0);
        talia_native::navigate_view::show(main, tx);
    });
    settle(&mut runtime);
    let button = path(&runtime, left, "to-end").expect("the way to the end on the left");
    assert!(button.rect[2] > 0.0, "{:?}", button.rect);
    assert!(path(&runtime, right, "to-end").is_none());
}

#[test]
fn find_shows_the_whole_script_of_a_workflows_thread_where_its_hit_is() {
    let mut runtime = scene("workflows-opening");
    let labelled = |runtime: &Runtime<App>, label: &str| {
        (runtime.elements().into_iter()).any(|one| one.label.as_deref() == Some(label))
    };
    assert!(labelled(&runtime, "Show full script"));
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.set_config(&json!({"threadFind": true, "settings": {}}));
    });
    let id = {
        let thread = main_of(&runtime).thread().expect("the thread");
        thread.items[0].message.clone().expect("the message")
    };
    runtime.key(command('f'));
    settle(&mut runtime);
    typed(&mut runtime, "judge");
    rest(&mut runtime);
    let number = finds(&runtime)[0].0;
    let listed = [(id.as_str(), 0, 1)];
    answer(&mut runtime, number, Ok(found(1, 0, &id, &listed)));
    assert!(labelled(&runtime, "Show less"), "the script is whole");
}

/// The marks of the messages stand in the space beside the conversation, also beside another pane.
#[test]
fn the_marks_of_the_messages_are_seen_beside_a_side_pane() {
    let mut runtime = scene("turns");
    runtime.click("panel-toggle");
    settle(&mut runtime);
    let all = runtime.elements();
    let rect = |key: &str| {
        let found = all.iter().find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let (rail, field) = (rect("overview-rail"), rect("message"));
    // Wide enough for a mark, where a narrow gutter has a strip of 8 that is not seen.
    assert!(rail[2] >= 16.0, "{rail:?}");
    assert!(rail[0] + rail[2] <= field[0], "{rail:?} {field:?}");
}
