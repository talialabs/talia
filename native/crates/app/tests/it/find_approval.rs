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
        if over == Over::Question {
            scenes::ssh_aside(app);
            return;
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
        Over::Message | Over::Peeking => "notice-1",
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
