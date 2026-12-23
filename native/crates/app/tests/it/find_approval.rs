//! The find bar lies over the transcript, where approval cards are: a press on an empty place of
//! the bar must not reach a card's "Allow" under it.

use rune::{ElementInfo, Key, Runtime};
use talia_native::app::{App, Screen, Server};
use talia_native::scenes;
use talia_native_client::Action;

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
            .filter(|one| one.key.as_deref() == Some("approve"))
            .last()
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
