//! A dialog and a question, on Rune's own clock. Where the card and what is in it stand is held
//! against the web app's own in a browser: `tests/web/dialog.json`, written by
//! `tools/parts-video/web-dialog.mjs`.

use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Key, KeyEvent, Mods, Runtime,
    ScrollSpec, Tx, col, el,
};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::button::{Button, Variant};
use talia_native_parts::dialog::{Act, Dialog, Question};
use talia_native_parts::{Paint, values};

static DOT: Icon = Icon {
    name: "test-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="4" fill="currentColor"/>"#,
};
const FRAME: f64 = 1.0 / 60.0;
/// The words of the browser's long question.
const LONG: &str = "Words that go on for longer than the window is high. ";

struct Page {
    kit: Kit,
    story: &'static str,
    open: bool,
    /// What the words of the question say, over and over.
    times: usize,
    outside: bool,
    /// A second button that opens it, there.
    under: Option<[f32; 4]>,
    /// What the app says of a press of the pointer.
    may: bool,
    done: Vec<&'static str>,
}

fn color(name: &str) -> Color {
    rune::hex(name).expect("a colour")
}

fn paint(kit: &Kit) -> Paint<'_> {
    Paint {
        kit,
        ground: Color::WHITE,
        raised: Color::WHITE,
        words: Color::BLACK,
        muted: color("#636363"),
        line: color("#e2e2e2"),
        hover: Color::BLACK.alpha(0.06),
        input: color("#d4d4d8"),
        red: color("#fb2c36"),
        styled: false,
    }
}

fn button(page: &Page, key: &'static str, words: &str, variant: Variant) -> El {
    Button::new(words)
        .variant(variant)
        .build(paint(&page.kit))
        .key(key)
        .on_press(move |page: &mut Page| {
            page.done.push(key);
            page.open = false;
        })
}

fn close(page: &mut Page) {
    page.done.push("close");
    page.open = false;
}

fn asked(page: &Page) -> El {
    let words = if page.story == "question" {
        "It goes for good.".repeat(page.times)
    } else {
        LONG.repeat(60)
    };
    let no = |page: &mut Page| {
        page.done.push("no");
        page.open = false;
    };
    let act = Act::when(
        "yes",
        "Delete",
        |page: &Page, _: &Tx| page.may,
        |page: &mut Page, _: &mut Tx| page.done.push("yes"),
    );
    Question::new("over", "card", "Delete it?", close, ("no", "Cancel", no))
        .words(words)
        .act(act.variant(Variant::Destructive))
        .build(paint(&page.kit))
}

fn shown(page: &Page) -> El {
    let high = if page.story == "dialog-long" {
        1500.0
    } else {
        60.0
    };
    let inside = col().key("inside").h(high).child(el().grow(1.0));
    let foot = (page.story != "dialog-plain").then(|| {
        [
            button(page, "no", "Cancel", Variant::Outline),
            button(page, "save", "Save", Variant::Default),
        ]
    });
    Dialog::new("over", "card", "Rename it", close)
        .words("It is called this everywhere.")
        .body([inside.child(el().key("last").h(10.0))])
        .foot(foot.into_iter().flatten())
        .cross("cross", &DOT)
        .closes_outside(page.outside)
        .build(paint(&page.kit))
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let open = Button::new("Open")
        .build(paint(&page.kit))
        .key("open")
        .on_press(|page: &mut Page| page.open = true)
        .press_on_return();
    let behind = col()
        .key("behind")
        .h(100.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(col().key("behind-inside").h(900.0));
    let under = page.under.map(|[x, y, wide, high]| {
        let under = el().key("under").absolute(x, y).size(wide, high);
        under.on_press(|page: &mut Page| page.open = true)
    });
    let window = col().w_full().h_full().child(open).child(behind);
    let window = window.children(under);
    window.children(page.open.then(|| {
        if page.story.starts_with("question") {
            asked(page)
        } else {
            shown(page)
        }
    }))
}

fn window(story: &'static str, size: [f32; 2]) -> Runtime<Page> {
    let size = (size[0], size[1]);
    let spec = AppSpec::new("parts", size, || unreachable!(), view);
    let host = Host::new_with(spec, move || Page {
        kit: Kit::from_palette(PaletteSeed {
            bg: Color::WHITE,
            fg: Color::BLACK,
            accent: color("#1b4ed8"),
        }),
        story,
        open: false,
        times: 1,
        outside: false,
        under: None,
        may: true,
        done: Vec::new(),
    });
    let mut runtime = host.headless_runtime(size, Env::new(false, 1.0));
    pass(&mut runtime, 0.1);
    runtime
}

/// So many seconds go by.
fn pass(runtime: &mut Runtime<Page>, seconds: f64) {
    for _ in 0..(seconds / FRAME).round() as usize {
        runtime.frame(FRAME);
    }
}

/// The keyboard is on what opens it, and opens it.
fn open(runtime: &mut Runtime<Page>) {
    runtime.update(|_, tx| tx.focus("open", true));
    runtime.frame(FRAME);
    press(runtime, Key::Enter);
    assert!(runtime.state.open);
}

fn press(runtime: &mut Runtime<Page>, key: Key) {
    runtime.key(KeyEvent::from(key));
    runtime.frame(FRAME);
}

fn element(runtime: &Runtime<Page>, key: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key) && !one.exiting)
}

fn rect(runtime: &Runtime<Page>, key: &str) -> [f32; 4] {
    let found = element(runtime, key);
    found.unwrap_or_else(|| panic!("no {key}")).rect
}

fn focused(runtime: &Runtime<Page>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

fn numbers(value: &Value) -> Vec<f32> {
    let all = value.as_array().unwrap_or_else(|| panic!("{value}"));
    { all.iter() }
        .map(|one| one.as_f64().expect("a number") as f32)
        .collect()
}

/// Within a point: the browser puts what it centres on half a one.
fn near(what: &str, ours: &[f32], webs: &[f32]) {
    let close = ours.iter().zip(webs).all(|(a, b)| (a - b).abs() <= 1.0);
    assert!(close, "{what}: {ours:?}, on the web {webs:?}");
}

#[test]
fn the_card_and_what_is_in_it_stand_where_the_webs_do() {
    let web: Value = serde_json::from_str(include_str!("web/dialog.json")).expect("the answers");
    for size in ["usual", "low"] {
        for story in [
            "question",
            "question-long",
            "dialog",
            "dialog-long",
            "dialog-plain",
        ] {
            let what = |part: &str| format!("{part} of {story}, {size}");
            let said = &web[size][story];
            let sides = numbers(&web[size]["window"]);
            let mut runtime = window(story, [sides[0], sides[1]]);
            open(&mut runtime);
            pass(&mut runtime, 1.0);
            let card = rect(&runtime, "card");
            near(&what("the card"), &card, &numbers(&said["card"]));
            let inside = |key: &str| {
                let [x, y, wide, high] = rect(&runtime, key);
                [x - card[0], y - card[1], wide, high]
            };
            // Of words that do not scroll the width is their own.
            let words = numbers(&said["words"]["box"]);
            if story.starts_with("question") {
                near(&what("the words"), &inside("card-words"), &words);
            } else {
                near(&what("the words"), &inside("card-words")[..2], &words[..2]);
                near(
                    &what("the body"),
                    &inside("card-body"),
                    &numbers(&said["body"]),
                );
                near(
                    &what("what is in it"),
                    &inside("inside"),
                    &numbers(&said["inside"]),
                );
                near(
                    &what("the cross"),
                    &inside("cross"),
                    &numbers(&said["cross"]),
                );
            }
            let title = runtime.elements().into_iter();
            let title = { title }
                .find(|one| {
                    let text = one.text.as_deref();
                    text == Some("Delete it?") || text == Some("Rename it")
                })
                .expect("the heading");
            near(
                &what("the heading"),
                &[title.rect[0] - card[0], title.rect[1] - card[1]],
                &numbers(&said["title"]["box"])[..2],
            );
            assert_eq!(title.rect[3], 20.0, "{}", what("the heading's line"));
            for (key, words) in [("no", "Cancel"), ("yes", "Delete"), ("save", "Save")] {
                let theirs = &said["buttons"][words];
                if theirs.is_null() {
                    continue;
                }
                let theirs = numbers(theirs);
                let [x, y, wide, high] = inside(key);
                // The two draw letters of another width, and each machine does. The room beside them is
                // held against the web's in `button.rs`; the last button ends at the same place.
                near(&what(words), &[y, high], &[theirs[1], theirs[3]]);
                if key != "no" {
                    near(&what(words), &[x + wide], &[theirs[0] + theirs[2]]);
                }
            }
        }
    }
    assert_eq!(
        web["usual"]["question"]["corner"],
        f64::from(values::DIALOG_ROUND)
    );
}

#[test]
fn a_narrow_and_a_very_low_window_hide_nothing() {
    for size in [[400.0, 700.0], [400.0, 200.0], [1200.0, 180.0]] {
        for story in ["question", "question-long", "dialog", "dialog-long"] {
            let mut runtime = window(story, size);
            open(&mut runtime);
            pass(&mut runtime, 1.0);
            let keys = if story.starts_with("question") {
                ["card", "no", "yes"]
            } else {
                ["cross", "no", "save"]
            };
            for key in keys {
                let [x, y, wide, high] = rect(&runtime, key);
                let inside = x >= 0.0 && y >= 0.0 && x + wide <= size[0] && y + high <= size[1];
                assert!(
                    inside,
                    "{key} of {story} in {size:?}: {:?}",
                    [x, y, wide, high]
                );
            }
            if story != "dialog-long" {
                continue;
            }
            // From a button of the foot, and nothing behind it moves.
            let behind = rect(&runtime, "behind-inside");
            // The lowest window leaves the body less than the last line and the room under it.
            let mut seen = false;
            for _ in 0..80 {
                press(&mut runtime, Key::PageDown);
                let [_, top, _, high] = rect(&runtime, "card-body");
                let [_, y, _, last] = rect(&runtime, "last");
                seen |= y < top + high && y + last > top;
            }
            pass(&mut runtime, 0.5);
            let [_, top, _, high] = rect(&runtime, "card-body");
            let [_, y, _, last] = rect(&runtime, "last");
            let end = y + last + values::DIALOG_PAD;
            assert!(
                seen && (end - top - high).abs() <= 1.0,
                "{size:?}: the last line at {y}, the body from {top}, {high} high"
            );
            assert_eq!(rect(&runtime, "behind-inside"), behind);
        }
    }
}

#[test]
fn the_heading_of_a_question_stays_whole_in_the_lowest_window() {
    let mut runtime = window("question-long", [400.0, 130.0]);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    let title = { runtime.elements().into_iter() }
        .find(|one| one.text.as_deref() == Some("Delete it?"))
        .expect("the heading");
    let [_, y, _, high] = title.rect;
    let no = rect(&runtime, "no");
    let line = no[1] - values::DIALOG_FOOT;
    assert!(
        y >= 0.0 && y + high <= line,
        "{:?}, the line at {line}",
        title.rect
    );
    assert!(no[1] + no[3] <= 130.0, "{no:?}");
}

#[test]
fn it_grows_and_fades_in_and_asks_for_no_frame_then() {
    let mut runtime = window("question", [800.0, 600.0]);
    open(&mut runtime);
    let [_, _, wide, _] = rect(&runtime, "card");
    assert!(wide < 393.5, "it begins at 98%: {wide}");
    pass(&mut runtime, 0.1);
    let card = element(&runtime, "card").expect("the card");
    assert!((392.0..400.0).contains(&card.rect[2]), "{:?}", card.rect);
    let ground = element(&runtime, "over").expect("the ground");
    assert!((0.2..0.95).contains(&ground.opacity), "{}", ground.opacity);
    pass(&mut runtime, 0.2);
    let card = element(&runtime, "card").expect("the card");
    assert_eq!((card.rect[2], card.opacity), (400.0, 1.0));
    pass(&mut runtime, 1.0);
    assert!(!runtime.frame(FRAME), "a frame at rest");

    // It is seen for as long while it goes, and takes no press any more.
    press(&mut runtime, Key::Escape);
    pass(&mut runtime, 0.1);
    let all = runtime.elements();
    let card = all.iter().find(|one| one.key.as_deref() == Some("card"));
    assert!(card.is_some_and(|one| one.exiting), "it goes at once");
    pass(&mut runtime, 0.3);
    assert!(element(&runtime, "card").is_none());
    assert!(!runtime.elements().iter().any(|one| one.exiting));
    assert_eq!(runtime.state.done, ["close"]);
}

#[test]
fn it_is_there_at_once_where_the_system_wants_less_motion() {
    let mut runtime = window("question", [800.0, 600.0]);
    runtime.set_system_reduced_motion(true);
    open(&mut runtime);
    let [_, _, wide, _] = rect(&runtime, "card");
    assert_eq!(wide, 400.0, "it grows");
}

fn middle([x, y, wide, high]: [f32; 4]) -> [f32; 2] {
    [x + wide / 2.0, y + high / 2.0]
}

/// Down and up, without a move before it.
fn tap(runtime: &mut Runtime<Page>, [x, y]: [f32; 2]) {
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

/// A hand goes to the button and rests there.
fn go_to(runtime: &mut Runtime<Page>, [x, y]: [f32; 2]) {
    for aside in [12.0, 6.0, 0.0] {
        runtime.pointer_move(x - aside, y);
        runtime.frame(FRAME);
    }
}

#[test]
fn what_deletes_takes_no_press_that_was_meant_for_something_else() {
    let mut runtime = window("question", [800.0, 600.0]);
    open(&mut runtime);
    pass(&mut runtime, 0.3);
    // The pointer is there at once, as one that did not move while the question came to it.
    runtime.click("yes");
    runtime.frame(FRAME);
    assert!(runtime.state.done.is_empty(), "a double click deletes");
    pass(&mut runtime, 0.4);
    runtime.click("yes");
    runtime.frame(FRAME);
    assert_eq!(runtime.state.done, ["yes"]);

    // More is said, the card grows, and the button goes down.
    let before = rect(&runtime, "yes");
    runtime.update(|page, _| page.times = 20);
    runtime.frame(FRAME);
    pass(&mut runtime, 0.1);
    assert!(rect(&runtime, "yes")[1] > before[1] + 10.0);
    runtime.click("yes");
    runtime.frame(FRAME);
    assert_eq!(runtime.state.done, ["yes"], "one that just moved");
    pass(&mut runtime, 0.6);
    runtime.click("yes");
    runtime.frame(FRAME);
    assert_eq!(runtime.state.done, ["yes", "yes"]);
}

/// Milliseconds from the press that opens the question to the first one that agrees to it, with
/// `press` tried after so many frames, each time in a window of its own.
fn first_heard(
    opened: impl Fn(&mut Runtime<Page>),
    press: impl Fn(&mut Runtime<Page>, usize),
) -> usize {
    let frames = (1..120).find(|frames| {
        let mut runtime = window("question", [800.0, 600.0]);
        opened(&mut runtime);
        press(&mut runtime, *frames);
        !runtime.state.done.is_empty()
    });
    (frames.expect("it is never heard") as f64 * FRAME * 1000.0).round() as usize
}

/// The numbers the README has.
#[test]
fn a_hand_that_means_it_and_the_keyboard_hardly_wait() {
    let spot = {
        let mut runtime = window("question", [800.0, 600.0]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        rect(&runtime, "yes")
    };
    let [x, y] = middle(spot);
    // The pointer goes to and fro on the button while the question opens.
    let hand = first_heard(open, |runtime, frames| {
        for at in 1..frames {
            runtime.pointer_move(if at % 2 == 0 { x } else { x - 8.0 }, y);
            runtime.frame(FRAME);
        }
        let at = if frames % 2 == 1 { x } else { x - 8.0 };
        tap(runtime, [at, y]);
    });
    assert!((200..=250).contains(&hand), "a hand: {hand} ms");
    // The second press of a double click, where the first was.
    let twice = first_heard(
        |runtime| {
            runtime.update(|page, _| page.under = Some(spot));
            runtime.pointer_move(x, y);
            runtime.frame(FRAME);
            tap(runtime, [x, y]);
            assert!(runtime.state.open);
        },
        |runtime, frames| {
            pass(runtime, (frames - 1) as f64 * FRAME);
            tap(runtime, [x, y]);
        },
    );
    assert!((500..=550).contains(&twice), "at one place: {twice} ms");
    let key = first_heard(open, |runtime, frames| {
        pass(runtime, (frames - 1) as f64 * FRAME);
        press(runtime, Key::Tab);
        press(runtime, Key::Enter);
    });
    assert!(key <= 17, "a key: {key} ms");
}

#[test]
fn a_press_that_is_not_heard_dims_the_button_and_the_next_one_is_heard() {
    let mut runtime = window("question", [800.0, 600.0]);
    open(&mut runtime);
    let at = middle(rect(&runtime, "yes"));
    go_to(&mut runtime, at);
    // The app takes it for a part of an earlier one: also when the card is open.
    runtime.update(|page, _| page.may = false);
    pass(&mut runtime, 0.6);
    let opacity = |runtime: &Runtime<Page>| element(runtime, "yes").expect("the act").opacity;
    assert_eq!(opacity(&runtime), 1.0);
    tap(&mut runtime, at);
    pass(&mut runtime, 0.12);
    assert!(opacity(&runtime) < 0.7, "{}", opacity(&runtime));
    assert!(runtime.state.done.is_empty());
    pass(&mut runtime, 0.6);
    assert_eq!(opacity(&runtime), 1.0);
    assert!(runtime.state.done.is_empty(), "it is done later by itself");
    assert!(!runtime.frame(FRAME), "a frame at rest");
    tap(&mut runtime, at);
    assert!(runtime.state.done.is_empty());

    // Too early, while the card opens: the hand presses again at once, and that is no accident.
    let mut runtime = window("question", [800.0, 600.0]);
    open(&mut runtime);
    go_to(&mut runtime, at);
    tap(&mut runtime, at);
    assert!(runtime.state.done.is_empty(), "while it moves");
    runtime.update(|page, _| page.may = false);
    pass(&mut runtime, 0.2);
    tap(&mut runtime, at);
    assert_eq!(runtime.state.done, ["yes"]);
}

#[test]
fn the_keyboard_stays_inside_and_goes_back() {
    let mut runtime = window("question", [800.0, 600.0]);
    open(&mut runtime);
    pass(&mut runtime, 0.6);
    assert_eq!(focused(&runtime).as_deref(), Some("no"), "Return says no");
    for mods in [
        Mods::default(),
        Mods {
            shift: true,
            ..Mods::default()
        },
    ] {
        for _ in 0..5 {
            runtime.key(KeyEvent {
                key: Key::Tab,
                mods,
            });
            runtime.frame(FRAME);
            let at = focused(&runtime).expect("the keyboard is somewhere");
            assert!(["no", "yes"].contains(&at.as_str()), "it went to {at}");
        }
    }
    // Beside it: nothing.
    runtime.pointer_down(5.0, 5.0);
    runtime.pointer_up(5.0, 5.0);
    runtime.frame(FRAME);
    assert!(runtime.state.open && runtime.state.done.is_empty());
    press(&mut runtime, Key::Escape);
    pass(&mut runtime, 0.5);
    assert_eq!(runtime.state.done, ["close"]);
    assert_eq!(focused(&runtime).as_deref(), Some("open"));

    open(&mut runtime);
    pass(&mut runtime, 0.1);
    press(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.done, ["close", "no"]);
}

#[test]
fn a_dialog_closes_by_its_cross_and_beside_it_only_where_it_may() {
    let mut runtime = window("dialog", [800.0, 600.0]);
    let beside = |runtime: &mut Runtime<Page>| {
        runtime.pointer_down(5.0, 5.0);
        runtime.pointer_up(5.0, 5.0);
        runtime.frame(FRAME);
    };
    open(&mut runtime);
    pass(&mut runtime, 0.6);
    beside(&mut runtime);
    assert!(runtime.state.open, "what was typed is gone");
    runtime.click("cross");
    pass(&mut runtime, 0.5);
    assert!(!runtime.state.open);
    runtime.update(|page, _| page.outside = true);
    open(&mut runtime);
    pass(&mut runtime, 0.6);
    beside(&mut runtime);
    assert!(!runtime.state.open);
    assert_eq!(runtime.state.done, ["close", "close"]);
}
