//! The find bar, a message and the question of `ssh` that stands aside lie over the transcript,
//! where approval cards are: a press on an empty place of one must not reach an "Allow" under it.

use std::cell::Cell;

use rune::{ElementInfo, Key, KeyEvent, Mods, Runtime, clipboard};
use talia_native::app::notices::Notice;
use talia_native::app::{App, Screen, Server};
use talia_native::scenes;

use crate::{FRAME, scene_in, settle};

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

fn holds([x, y, wide, high]: [f32; 4], px: f32, py: f32) -> bool {
    px >= x && px < x + wide && py >= y && py < y + high
}

/// A point of the bar with nothing of its own to press, over an "Allow": on its words that
/// count the matches, or on its padding.
fn over_allow(runtime: &Runtime<App>, words: bool) -> Option<(f32, f32)> {
    let all: Vec<ElementInfo> = runtime.elements().into_iter().collect();
    let bar = all
        .iter()
        .find(|one| one.key.as_deref() == Some("thread-find"))?;
    let count = { all.iter() }
        .find(|one| one.key.as_deref() == Some("thread-find-count"))?
        .rect;
    let inside = format!("{}/", bar.path);
    let own: Vec<[f32; 4]> = (all.iter())
        .filter(|one| one.path.starts_with(&inside) && ["button", "textbox"].contains(&one.role))
        .map(|one| one.rect)
        .collect();
    let allows: Vec<[f32; 4]> = (all.iter())
        .filter(|one| one.key.as_deref() == Some("approve"))
        .map(|one| one.rect)
        .collect();
    let [left, top, wide, high] = bar.rect;
    let mut y = top + 1.0;
    while y < top + high - 1.0 {
        let mut x = left + 1.0;
        while x < left + wide - 1.0 {
            if holds(count, x, y) == words
                && !own.iter().any(|rect| holds(*rect, x, y))
                && allows.iter().any(|rect| holds(*rect, x, y))
            {
                return Some((x, y));
            }
            x += 2.0;
        }
        y += 1.0;
    }
    None
}

/// The pointer pressed at a place: what that asked of the server.
fn press(runtime: &mut Runtime<App>, x: f32, y: f32) -> Vec<String> {
    runtime.pointer_move(x, y);
    settle(runtime);
    let before = asked(runtime).len();
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    for _ in 0..60 {
        runtime.frame(FRAME);
    }
    settle(runtime);
    asked(runtime).split_off(before)
}

/// The scene, rolled to the end of the transcript.
fn at_the_end(size: (f32, f32)) -> Runtime<App> {
    let mut runtime = scene_in("thread-find-approvals", size, || scenes::NOW);
    settle(&mut runtime);
    for _ in 0..3 {
        runtime.wheel(size.0 / 2.0, size.1 / 2.0, -100_000.0);
        settle(&mut runtime);
    }
    runtime
}

/// In windows of the sizes people have: the transcript is rolled up by the wheel until an
/// "Allow" lies under an empty place of the bar, and the bar is pressed there. A line for each,
/// and whether any press asked something of the server.
pub(crate) fn presses() -> (String, bool, usize) {
    let (mut lines, mut sent, mut made) = (String::new(), false, 0);
    for size in [
        (1000.0, 700.0),
        (1280.0, 800.0),
        (1440.0, 900.0),
        (1920.0, 1080.0),
    ] {
        // What would be seen: an "Allow" in the open sends its answer.
        let mut runtime = at_the_end(size);
        let [x, y, w, h] = (runtime.elements().into_iter())
            .rfind(|one| one.key.as_deref() == Some("approve"))
            .expect("an Allow at the end")
            .rect;
        let control = press(&mut runtime, x + w / 2.0, y + h / 2.0).join("; ");
        assert!(control.contains("request-"), "{size:?}: {control}");
        for words in [true, false] {
            let place = if words { "count words" } else { "padding" };
            let mut runtime = at_the_end(size);
            let mut tried = 0;
            let mut got = String::new();
            for _ in 0..400 {
                if let Some((x, y)) = over_allow(&runtime, words) {
                    tried += 1;
                    got = press(&mut runtime, x, y).join("; ");
                    if !got.is_empty() {
                        got = format!("pressed at {x},{y}, SENT {got}");
                        sent = true;
                        break;
                    }
                }
                runtime.wheel(size.0 / 2.0, size.1 / 2.0, 6.0);
                settle(&mut runtime);
            }
            made += tried;
            lines += &format!("\n{size:?} {place}: {tried} presses over an Allow. {got}");
        }
    }
    (lines, sent, made)
}

#[test]
fn a_press_on_the_find_bar_does_not_allow_what_is_under_it() {
    let (lines, sent, made) = presses();
    println!("{lines}");
    assert!(!sent && made > 0, "{lines}");
}

/// The bar keeps the presses on its empty places, and its own controls still take theirs.
#[test]
fn the_find_bar_s_field_arrows_and_close_take_a_pointer() {
    let mut runtime = at_the_end((1280.0, 800.0));
    let middle = |runtime: &Runtime<App>, key: &str| {
        let all = runtime.elements();
        let found = all.iter().find(|one| one.key.as_deref() == Some(key));
        let [x, y, w, h] = found.unwrap_or_else(|| panic!("no {key}")).rect;
        (x + w / 2.0, y + h / 2.0)
    };
    let find = |runtime: &Runtime<App>| {
        let main = runtime.state.main().expect("the main screen");
        let find = main.navigate.find.as_ref();
        find.map(|find| (find.query.text.to_string(), find.label()))
    };
    let shown = |words: &str, count: &str| Some((words.to_owned(), count.to_owned()));
    assert_eq!(find(&runtime), shown("lamp", "25/27"));
    for (key, count) in [
        ("thread-find-next", "26/27"),
        ("thread-find-previous", "25/27"),
    ] {
        let (x, y) = middle(&runtime, key);
        press(&mut runtime, x, y);
        assert_eq!(find(&runtime), shown("lamp", count), "{key}");
    }
    // The keyboard is in the message first, and a press on the field takes it there.
    runtime.click("message");
    let (x, y) = middle(&runtime, "thread-find-field");
    press(&mut runtime, x, y);
    runtime.key(Key::Text("s".to_owned()).into());
    settle(&mut runtime);
    let words = find(&runtime).expect("find").0;
    assert!(words.len() == 5 && words.contains('s'), "{words}");
    let (x, y) = middle(&runtime, "thread-find-close");
    press(&mut runtime, x, y);
    assert_eq!(find(&runtime), None);
}

const SIZES: [(f32, f32); 4] = [
    (1000.0, 700.0),
    (1280.0, 800.0),
    (1440.0, 900.0),
    (1920.0, 1080.0),
];

thread_local! {
    static LATER: Cell<i64> = const { Cell::new(0) };
}

fn clock() -> i64 {
    scenes::NOW + LATER.with(Cell::get)
}

#[derive(Clone, Copy, PartialEq)]
enum Over {
    Nothing,
    Message,
    Question,
    Peeking,
}

/// The thread of commands that wait, with no find bar, and `over` lying on it.
fn with(over: Over, size: (f32, f32)) -> Runtime<App> {
    let mut runtime = scene_in("thread-find-approvals", size, clock);
    settle(&mut runtime);
    runtime.click("thread-find-close");
    settle(&mut runtime);
    for _ in 0..3 {
        runtime.wheel(size.0 / 2.0, size.1 / 2.0, -100_000.0);
        settle(&mut runtime);
    }
    runtime.update(|app, _| {
        match over {
            Over::Nothing => return,
            Over::Question => return scenes::ssh_aside(app),
            Over::Message | Over::Peeking => {}
        }
        let main = app.main_mut().expect("the main screen");
        let said = "The server did not answer.\n".repeat(8);
        main.notify(Notice::error("Failed to rename thread").text(said));
        if over == Over::Peeking {
            main.notify(Notice::error("Failed to move thread"));
        }
    });
    // The pointer is where the find bar's close was: on a stack it would spread it out.
    runtime.pointer_move(size.0 / 2.0, size.1 / 2.0);
    for _ in 0..60 {
        runtime.frame(FRAME);
    }
    settle(&mut runtime);
    runtime
}

fn card(over: Over) -> &'static str {
    match over {
        Over::Question => "ssh-question",
        Over::Nothing | Over::Message | Over::Peeking => "notice-1",
    }
}

fn found(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    { runtime.elements().into_iter() }.find(|one| one.key.as_deref() == Some(key))
}

/// Where something of the card is.
fn part(runtime: &Runtime<App>, card: &str, key: &str) -> [f32; 4] {
    let inside = format!("{}/", found(runtime, card).expect("the card").path);
    let all = runtime.elements();
    let part =
        (all.iter()).find(|one| one.path.starts_with(&inside) && one.key.as_deref() == Some(key));
    part.unwrap_or_else(|| panic!("no {key} in {card}")).rect
}

fn middle([x, y, wide, high]: [f32; 4]) -> (f32, f32) {
    (x + wide / 2.0, y + high / 2.0)
}

/// A point of the card with no control and no words to mark, over an "Allow"; of one that
/// peeks, where the card in front of it is not.
fn blank_over_allow(runtime: &Runtime<App>, over: Over) -> Option<(f32, f32)> {
    let all: Vec<ElementInfo> = runtime.elements().into_iter().collect();
    let found = all
        .iter()
        .find(|one| one.key.as_deref() == Some(card(over)))?;
    let inside = format!("{}/", found.path);
    let own: Vec<[f32; 4]> = (all.iter())
        .filter(|one| {
            one.path.starts_with(&inside)
                && (["button", "textbox"].contains(&one.role)
                    || matches!(one.key.as_deref(), Some("title" | "text")))
        })
        .chain(
            (all.iter())
                .filter(|one| over == Over::Peeking && one.key.as_deref() == Some("notice-2")),
        )
        .map(|one| one.rect)
        .collect();
    let allows: Vec<[f32; 4]> = (all.iter())
        .filter(|one| one.key.as_deref() == Some("approve"))
        .map(|one| one.rect)
        .collect();
    let [left, top, wide, high] = found.rect;
    let mut y = top + 1.0;
    while y < top + high - 1.0 {
        let mut x = left + 1.0;
        while x < left + wide - 1.0 {
            if !own.iter().any(|rect| holds(*rect, x, y))
                && allows.iter().any(|rect| holds(*rect, x, y))
            {
                return Some((x, y));
            }
            x += 2.0;
        }
        y += 1.0;
    }
    None
}

/// Rolls until the card has a blank place over an "Allow".
fn roll_under(runtime: &mut Runtime<App>, over: Over, size: (f32, f32)) -> Option<(f32, f32)> {
    for _ in 0..300 {
        if let Some(at) = blank_over_allow(runtime, over) {
            return Some(at);
        }
        runtime.wheel(size.0 / 2.0, size.1 / 2.0, 6.0);
        settle(runtime);
    }
    None
}

/// In each window: every place the roll brings an "Allow" under the card is pressed.
fn pressed_through(over: Over) -> (String, bool, usize) {
    let (mut lines, mut sent, mut made) = (String::new(), false, 0);
    for size in SIZES {
        let mut runtime = with(over, size);
        let mut tried = 0;
        let mut got = String::new();
        for _ in 0..300 {
            if let Some((x, y)) = blank_over_allow(&runtime, over) {
                tried += 1;
                if over == Over::Peeking {
                    let wide = |key| found(&runtime, key).expect("a card").rect[2];
                    assert!(wide("notice-1") < wide("notice-2"), "it only peeks");
                }
                // At once: a pointer that rests on the stack spreads it out.
                runtime.pointer_move(x, y);
                let before = asked(&runtime).len();
                runtime.pointer_down(x, y);
                runtime.frame(FRAME);
                runtime.pointer_up(x, y);
                for _ in 0..60 {
                    runtime.frame(FRAME);
                }
                settle(&mut runtime);
                got = asked(&runtime).split_off(before).join("; ");
                if !got.is_empty() {
                    got = format!("pressed at {x},{y}, SENT {got}");
                    sent = true;
                    break;
                }
                runtime.pointer_move(size.0 / 2.0, size.1 / 2.0);
                for _ in 0..60 {
                    runtime.frame(FRAME);
                }
                settle(&mut runtime);
            }
            runtime.wheel(size.0 / 2.0, size.1 / 2.0, 6.0);
            settle(&mut runtime);
        }
        made += tried;
        lines += &format!("\n{size:?}: {tried} presses over an Allow. {got}");
    }
    (lines, sent, made)
}

fn keeps_presses(over: Over) {
    let (lines, sent, made) = pressed_through(over);
    println!("{lines}");
    assert!(!sent && made > 0, "{lines}");
}

#[test]
fn a_press_on_a_message_allows_nothing_under_it() {
    // What would be seen: an "Allow" in the open sends its answer.
    for size in SIZES {
        let mut runtime = with(Over::Message, size);
        let allow = (runtime.elements().into_iter())
            .rfind(|one| one.key.as_deref() == Some("approve"))
            .expect("an Allow at the end");
        let (x, y) = middle(allow.rect);
        let control = press(&mut runtime, x, y).join("; ");
        assert!(control.contains("request-"), "{size:?}: {control}");
    }
    keeps_presses(Over::Message);
}

#[test]
fn a_press_on_the_ssh_question_aside_allows_nothing_under_it() {
    keeps_presses(Over::Question);
}

#[test]
fn a_press_on_a_message_that_peeks_allows_nothing_under_it() {
    keeps_presses(Over::Peeking);
}

#[test]
fn a_message_s_close_copy_more_and_words_take_a_pointer() {
    let size = (1280.0, 800.0);
    let mut runtime = with(Over::Message, size);
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let (x, y) = middle(part(&runtime, "notice-1", "copy"));
    press(&mut runtime, x, y);
    let copied = board.text().expect("copied");
    assert!(copied.contains("did not answer"), "{}", &*copied);

    let [x, y, wide, high] = part(&runtime, "notice-1", "title");
    runtime.pointer_move(x + 0.5, y + high / 2.0);
    settle(&mut runtime);
    runtime.pointer_down(x + 0.5, y + high / 2.0);
    runtime.frame(FRAME);
    runtime.pointer_move(x + wide - 0.5, y + high / 2.0);
    runtime.frame(FRAME);
    runtime.pointer_up(x + wide - 0.5, y + high / 2.0);
    settle(&mut runtime);
    let mods = Mods {
        cmd: true,
        ctrl: !cfg!(target_os = "macos"),
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    };
    let key = Key::Command('c');
    runtime.key(KeyEvent { key, mods });
    settle(&mut runtime);
    let marked = board.text().expect("copied");
    assert_eq!(&*marked, "Failed to rename thread");

    let (x, y) = middle(part(&runtime, "notice-1", "more"));
    press(&mut runtime, x, y);
    let more =
        { runtime.elements().into_iter() }.any(|one| one.label.as_deref() == Some("Show less"));
    assert!(more, "all of it is shown");

    let at = roll_under(&mut runtime, Over::Message, size).expect("over an Allow");
    assert!(press(&mut runtime, at.0, at.1).is_empty());
    let (x, y) = middle(part(&runtime, "notice-1", "close"));
    press(&mut runtime, x, y);
    assert!(found(&runtime, "notice-1").is_none(), "closed");
    waits(&mut runtime, 300);
    let sent = press(&mut runtime, at.0, at.1).join("; ");
    assert!(sent.contains("request-"), "{sent}");
}

#[test]
fn the_ssh_question_s_field_cancel_and_submit_take_a_pointer() {
    let size = (1280.0, 800.0);
    let typed = |runtime: &Runtime<App>| {
        let asked = runtime.state.ssh.asked();
        asked.map(|(one, _)| one.answer.text.to_string())
    };
    for button in ["ssh-cancel", "ssh-yes:1"] {
        let mut runtime = with(Over::Question, size);
        let inside = format!("{}/", found(&runtime, "ssh-question").expect("asked").path);
        let field = (runtime.elements().into_iter())
            .find(|one| one.role == "textbox" && one.path.starts_with(&inside))
            .expect("its field");
        let (x, y) = middle(field.rect);
        press(&mut runtime, x, y);
        crate::enter_text(&mut runtime, "tide");
        assert_eq!(typed(&runtime).as_deref(), Some("tide"));
        // The button that answers does nothing in its first moment.
        LATER.with(|later| later.set(later.get() + 10_000));
        let (x, y) = middle(part(&runtime, "ssh-question", button));
        press(&mut runtime, x, y);
        assert_eq!(typed(&runtime), None, "{button}");
        assert!(found(&runtime, "ssh-question").is_none(), "{button}");
    }
}

fn waits(runtime: &mut Runtime<App>, millis: i64) {
    for _ in 0..millis / 20 {
        LATER.with(|later| later.set(later.get() + 20));
        runtime.update(|_, _| ());
        runtime.frame(FRAME);
    }
}

/// The windows in which a message can lie over an "Allow"; in wider ones the page is left of it.
const NARROW: [(f32, f32); 2] = [SIZES[0], SIZES[1]];

fn stacked(count: u64, size: (f32, f32)) -> Runtime<App> {
    stacked_at(count, size, false)
}

/// Long, so that the button reaches as far right as an "Allow" does.
const ACTION: &str = "Look at it and at all else that came with it";

/// The thread of commands that wait, and this many messages with a button each; `low`: they
/// stand below the tools of a page.
fn stacked_at(count: u64, size: (f32, f32), low: bool) -> Runtime<App> {
    let mut runtime = with(Over::Message, size);
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        main.dismiss_notice(1);
        for _ in 0..count {
            let notice = Notice::error("Failed to move thread").text("The disk is full.");
            // A look at every place takes longer than a message with a time of its own stays.
            let notice = notice.stays().action(ACTION, |_| ());
            main.notify(if low { notice.below_tools() } else { notice });
        }
    });
    waits(&mut runtime, 400);
    settle(&mut runtime);
    runtime
}

/// Where an "Allow" lies under this height of the messages.
fn allow_at(runtime: &Runtime<App>, y: f32) -> Option<f32> {
    let all = runtime.elements();
    let [left, _, wide, _] = found(runtime, "notices")?.rect;
    (all.iter())
        .filter(|one| one.key.as_deref() == Some("approve"))
        .map(|one| one.rect)
        .filter(|[_, top, _, high]| (*top..top + high).contains(&y))
        .map(|[x, _, w, _]| (x.max(left + 40.0) + (x + w).min(left + wide)) / 2.0)
        .find(|x| (left + 40.0..left + wide).contains(x))
}

/// The pointer pressed where it is, and what that asked of the server.
fn press_here(runtime: &mut Runtime<App>, x: f32, y: f32) -> String {
    let before = asked(runtime).len();
    runtime.pointer_down(x, y);
    runtime.frame(FRAME);
    runtime.pointer_up(x, y);
    waits(runtime, 100);
    settle(runtime);
    asked(runtime).split_off(before).join("; ")
}

fn off(runtime: &mut Runtime<App>, size: (f32, f32)) {
    runtime.pointer_move(size.0 / 2.0, size.1 / 2.0);
    waits(runtime, 100);
    settle(runtime);
}

fn rolls(runtime: &mut Runtime<App>, size: (f32, f32)) {
    runtime.wheel(size.0 / 2.0, size.1 / 2.0, 6.0);
    settle(runtime);
}

/// The pointer comes onto the strip of a message that peeks: the stack spreads, and the place
/// under the pointer becomes the gap between two cards.
#[test]
fn a_press_while_messages_spread_allows_nothing_under_them() {
    let (mut lines, mut sent, mut in_gap) = (String::new(), false, false);
    for size in NARROW {
        for count in [2, 3] {
            for wait in [0, 100, 500] {
                let mut runtime = stacked(count, size);
                let strip = |runtime: &Runtime<App>, of: u64| {
                    let [_, y, _, high] = found(runtime, &format!("notice-{of}")).expect("it").rect;
                    y + high - 4.0
                };
                for of in 2..=count {
                    let y = strip(&runtime, of);
                    let mut tried = 0;
                    for _ in 0..300 {
                        if let Some(x) = allow_at(&runtime, y) {
                            tried += 1;
                            runtime.pointer_move(x, y);
                            waits(&mut runtime, wait);
                            let [_, front, _, high] =
                                found(&runtime, &format!("notice-{}", count + 1))
                                    .expect("it")
                                    .rect;
                            let [_, behind, _, _] = found(&runtime, &format!("notice-{count}"))
                                .expect("it")
                                .rect;
                            // At once they are not laid out anew yet, and after 100 ms on the way.
                            let spread = behind >= front + high;
                            assert!(
                                spread || wait < 500,
                                "they spread out: {size:?} {count} cards, {wait} ms, strip {of}, try {tried}, \
                                 {x},{y}: front {front} {high}, behind {behind} {lines}"
                            );
                            in_gap |= spread && (front + high..behind).contains(&y);
                            let got = press_here(&mut runtime, x, y);
                            if !got.is_empty() {
                                sent = true;
                                lines += &format!(
                                    "\n{size:?} {count} cards, {wait} ms, {x},{y}: SENT {got}"
                                );
                                break;
                            }
                            off(&mut runtime, size);
                        }
                        if tried == 3 {
                            break;
                        }
                        rolls(&mut runtime, size);
                    }
                    lines += &format!("\n{size:?} {count} cards, {wait} ms, strip {of}: {tried}");
                    assert!(tried > 0, "{lines}");
                }
            }
        }
    }
    println!("{lines}");
    assert!(!sent && in_gap, "in a gap: {in_gap} {lines}");
}

/// Every 2 px down the spread messages, their buttons left out, over an "Allow".
#[test]
fn no_height_of_spread_messages_allows_what_is_under_it() {
    let (mut lines, mut sent) = (String::new(), false);
    for size in NARROW {
        for count in [2, 3] {
            let mut runtime = stacked(count, size);
            let onto = |runtime: &mut Runtime<App>| {
                let [x, y, wide, high] = found(runtime, "notices").expect("messages").rect;
                runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
                settle(runtime);
            };
            onto(&mut runtime);
            let [_, top, _, high] = found(&runtime, "notices").expect("messages").rect;
            let own: Vec<[f32; 4]> = (runtime.elements().into_iter())
                .filter(|one| one.path.contains("/notices/") && one.role == "button")
                .map(|one| one.rect)
                .collect();
            let mut cards: Vec<[f32; 4]> = (runtime.elements().into_iter())
                .filter(|one| {
                    one.key
                        .as_deref()
                        .is_some_and(|key| key.starts_with("notice-"))
                })
                .map(|one| one.rect)
                .collect();
            cards.sort_by(|one, other| one[1].total_cmp(&other[1]));
            let gaps: Vec<(f32, f32)> = (cards.windows(2))
                .map(|pair| (pair[0][1] + pair[0][3], pair[1][1]))
                .collect();
            assert!(
                gaps.len() as u64 == count - 1 && gaps.iter().all(|(from, to)| to - from > 8.0),
                "{gaps:?}"
            );
            off(&mut runtime, size);
            let mut left: Vec<f32> = Vec::new();
            let mut y = top + 1.0;
            while y < top + high {
                left.push(y);
                y += 2.0;
            }
            let (all, mut skipped) = (left.len(), 0);
            let in_gap = |y: &f32| gaps.iter().any(|(from, to)| (*from..*to).contains(y));
            // A press on the page rolls it back to its end.
            for _ in 0..1500 {
                let now: Vec<(f32, f32)> = (left.iter())
                    .filter_map(|y| Some((allow_at(&runtime, *y)?, *y)))
                    .collect();
                for (x, y) in now {
                    left.retain(|other| (other - y).abs() > 0.5);
                    if own.iter().any(|rect| holds(*rect, x, y)) {
                        skipped += 1;
                        continue;
                    }
                    onto(&mut runtime);
                    runtime.pointer_move(x, y);
                    settle(&mut runtime);
                    let got = press_here(&mut runtime, x, y);
                    if !got.is_empty() {
                        sent = true;
                        lines += &format!("\n{size:?} {count} cards at {x},{y}: SENT {got}");
                    }
                    off(&mut runtime, size);
                }
                if sent || (left.len() * 4 < all && !left.iter().any(in_gap)) {
                    break;
                }
                rolls(&mut runtime, size);
            }
            lines += &format!(
                "\n{size:?} {count} cards: {all} heights, {skipped} on a button, never over an Allow: {left:?}"
            );
            let missed = left.iter().any(in_gap);
            assert!(
                sent || (!missed && left.len() * 2 < all),
                "gap missed: {missed} {lines}"
            );
        }
    }
    println!("{lines}");
    assert!(!sent, "{lines}");
}

/// A message closed by its button: the second press of a double one ends where it stood. (Its cross
/// is right of every "Allow": over the tabs of a page it is pressed in `notices.rs`.)
#[test]
fn the_second_press_on_a_button_that_closes_a_message_allows_nothing() {
    let (mut lines, mut sent) = (String::new(), false);
    for size in NARROW {
        for low in [false, true] {
            for wait in [0, 100, 200, 400] {
                let mut runtime = stacked_at(1, size, low);
                let [left, top, wide, high] = part(&runtime, "notice-2", "action");
                let y = top + high / 2.0;
                // The middle of what the button and an "Allow" under it share.
                let shared = |runtime: &Runtime<App>| {
                    { runtime.elements().into_iter() }
                        .filter(|one| one.key.as_deref() == Some("approve"))
                        .filter(|one| (one.rect[1]..one.rect[1] + one.rect[3]).contains(&y))
                        .map(|one| {
                            (
                                one.rect[0].max(left),
                                (one.rect[0] + one.rect[2]).min(left + wide),
                            )
                        })
                        .find(|(from, to)| to - from > 4.0)
                        .map(|(from, to)| (from + to) / 2.0)
                };
                let mut at = None;
                for _ in 0..300 {
                    at = shared(&runtime);
                    if at.is_some() {
                        break;
                    }
                    rolls(&mut runtime, size);
                }
                let x =
                    at.unwrap_or_else(|| panic!("no Allow under {left} {wide}, {size:?} {low}"));
                runtime.pointer_move(x, y);
                settle(&mut runtime);
                let before = asked(&runtime).len();
                runtime.pointer_down(x, y);
                runtime.frame(FRAME);
                runtime.pointer_up(x, y);
                waits(&mut runtime, 20);
                assert!(
                    found(&runtime, "notice-2").is_none_or(|one| one.exiting),
                    "closed"
                );
                waits(&mut runtime, wait);
                assert_eq!(
                    asked(&runtime).len(),
                    before,
                    "the first press is the message's"
                );
                let got = press_here(&mut runtime, x, y);
                lines += &format!("\n{size:?} low {low}, {wait} ms: {got}");
                if wait == 400 {
                    assert!(got.contains("request-"), "free again: {lines}");
                } else {
                    sent |= !got.is_empty();
                }
            }
        }
    }
    println!("{lines}");
    assert!(!sent, "{lines}");
}

/// Whether an "Allow" at this place answers on the same page, rolled as far, where no message ever
/// was; and what lies there.
fn page_answers(page: &mut Runtime<App>, size: (f32, f32), (x, y): (f32, f32)) -> (bool, String) {
    let there: Vec<String> = { page.elements().into_iter() }
        .filter(|one| holds(one.rect, x, y))
        .map(|one| format!("{} {:?}", one.path, one.rect))
        .collect();
    page.pointer_move(x, y);
    let got = press_here(page, x, y);
    off(page, size);
    let last = there.iter().rev().take(4).cloned().collect::<Vec<_>>();
    (got.contains("request-"), last.join(" < "))
}

/// Where nothing of a message is seen its place is free: an "Allow" there answers at once.
#[test]
fn beside_below_and_after_messages_an_allow_takes_its_press() {
    #[derive(Clone, Copy, Debug)]
    enum Now {
        Gone,
        One,
        Folded(u64),
        Spread(u64),
        Smaller,
    }
    let mut lines = String::new();
    for size in NARROW {
        for now in [
            Now::Gone,
            Now::One,
            Now::Folded(2),
            Now::Folded(3),
            Now::Spread(3),
            Now::Smaller,
        ] {
            for side in ["in it", "left", "below"] {
                let count = match now {
                    Now::Folded(count) | Now::Spread(count) => count,
                    Now::Gone | Now::One | Now::Smaller => 1,
                };
                let mut runtime = stacked(count, size);
                let whole = size;
                let mut size = size;
                match now {
                    Now::Gone => {
                        runtime.click("notice-2/close");
                        settle(&mut runtime);
                        off(&mut runtime, size);
                        waits(&mut runtime, 260);
                        settle(&mut runtime);
                        assert!(found(&runtime, "message-gone").is_none(), "{size:?}");
                        assert!(found(&runtime, "notices").is_none(), "{size:?}");
                    }
                    Now::Smaller => {
                        size.0 -= 60.0;
                        size.1 -= 60.0;
                        runtime.set_viewport(size, 1.0);
                        settle(&mut runtime);
                        off(&mut runtime, size);
                    }
                    Now::One | Now::Folded(_) | Now::Spread(_) => {}
                }
                // Spread again before each look: the roll takes the pointer away.
                let spreads = |runtime: &mut Runtime<App>| {
                    if matches!(now, Now::Spread(_)) {
                        let [x, y, wide, high] = found(runtime, "notices").expect("it").rect;
                        runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
                        settle(runtime);
                    }
                };
                spreads(&mut runtime);
                let cards: Vec<[f32; 4]> = { runtime.elements().into_iter() }
                    .filter(|one| {
                        let key = one.key.as_deref().unwrap_or_default();
                        key.starts_with("notice-") && !one.exiting
                    })
                    .map(|one| one.rect)
                    .collect();
                // The place of the messages: of one that is gone, where it was.
                let left = size.0 - 16.0 - 360.0;
                let low = cards.iter().map(|[_, y, _, high]| y + high);
                let low = low.fold(52.0_f32, f32::max);
                let free = |x: f32, y: f32| match side {
                    "in it" => x > left + 2.0 && (54.0..90.0).contains(&y),
                    "left" => x < left - 2.0 && x > left - 60.0 && y < low.max(90.0),
                    _ => x > left + 2.0 && y > low + 2.0 && y < low + 16.0,
                };
                if side == "in it" && !matches!(now, Now::Gone) {
                    continue;
                }
                off(&mut runtime, size);
                let over = |runtime: &Runtime<App>| {
                    { runtime.elements().into_iter() }
                        .filter(|one| one.key.as_deref() == Some("approve"))
                        .find_map(|one| {
                            let [x, y, wide, high] = one.rect;
                            let across = (0..wide as i32).step_by(3).map(|by| x + by as f32 + 1.0);
                            let points = across.flat_map(|x| {
                                (0..high as i32)
                                    .step_by(3)
                                    .map(move |by| (x, y + by as f32 + 1.0))
                            });
                            { points }.find(|(x, y)| free(*x, *y))
                        })
                };
                // The same page beside it, where no message ever was, rolled as far.
                let mut page = with(Over::Nothing, whole);
                if whole != size {
                    page.set_viewport(size, 1.0);
                    settle(&mut page);
                }
                off(&mut page, size);
                let (mut place, mut silent) = (None, 0);
                // In steps an "Allow" cannot jump over: it and the place are higher together.
                for _ in 0..100 {
                    if let Some(at) = over(&runtime) {
                        let (answers, there) = page_answers(&mut page, size, at);
                        if answers {
                            place = Some(at);
                            break;
                        }
                        silent += 1;
                        lines +=
                            &format!("\n{size:?} the page itself takes none at {at:?}: {there}");
                        if silent == 12 {
                            break;
                        }
                    }
                    for on in [&mut runtime, &mut page] {
                        on.wheel(size.0 / 2.0, size.1 / 2.0, 18.0);
                        settle(on);
                    }
                }
                let Some((x, y)) = place else {
                    lines += &format!("\n{size:?} {now:?} {side}: no Allow comes there");
                    continue;
                };
                spreads(&mut runtime);
                runtime.pointer_move(x, y);
                let got = press_here(&mut runtime, x, y);
                lines += &format!("\n{size:?} {now:?} {side} at {x},{y}: {got}");
                assert!(got.contains("request-"), "a dead place: {lines}");
            }
        }
    }
    println!("{lines}");
    for wanted in [
        "Gone in it at",
        "One below at",
        "Folded(3) below at",
        "Spread(3) below at",
    ] {
        assert!(lines.contains(wanted), "{wanted} was never tried: {lines}");
    }
}
