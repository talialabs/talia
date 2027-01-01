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
use talia_native_parts::{Paint, dialog, values};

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
    /// The question comes by itself.
    alone: bool,
    /// The key of the ground: another one is another question.
    over: &'static str,
    card: &'static str,
    title: &'static str,
    /// The act is at work, and what went wrong.
    busy: bool,
    error: Option<&'static str>,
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
        edge: color("#e2e2e2"),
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
    let words = if page.story != "question-long" {
        "It goes for good.".repeat(page.times)
    } else {
        LONG.repeat(60)
    };
    let no = |page: &mut Page| {
        page.done.push("no");
        page.open = false;
    };
    let more = (page.story == "question-more").then(|| col().key("more").h(30.0));
    let act = Act::when(
        "yes",
        "Delete",
        |page: &Page, _: &Tx| page.may,
        |page: &mut Page, _: &mut Tx| page.done.push("yes"),
    );
    let variant = match page.story {
        "question-act" => Variant::Default,
        _ => Variant::Destructive,
    };
    let question = Question::new(page.over, page.card, page.title, close, ("no", "Cancel"));
    let question = match page.story {
        "question-sign" => question.sign(el().key("sign").w(16.0).h(16.0)),
        "question-bar" => question.shows_bar(),
        "question-held" => question.held(page.busy),
        "question-act" | "question-act-deletes" => question.begins_at_act(),
        _ => question,
    };
    question
        .declines(no)
        .by_itself(page.alone)
        .words(words)
        .body(more)
        .error(page.error.map(str::to_owned))
        .act(
            act.variant(variant)
                .busy(page.busy)
                .disabled(page.story == "question-act" && !page.may),
        )
        .build(paint(&page.kit))
}

fn shown(page: &Page) -> El {
    let dialog = Dialog::new("over", "card", "Rename it", close);
    if page.story == "dialog-own" {
        let act = Act::new("yes", "Delete", |page: &mut Page, _: &mut Tx| {
            page.done.push("yes");
        });
        return dialog
            .untitled()
            .plain(col().key("own").h(90.0), "own")
            .error(page.error.map(str::to_owned))
            .left(button(page, "left", "More", Variant::Ghost))
            .foot([button(page, "no", "Cancel", Variant::Secondary)])
            .act(act.variant(Variant::Destructive))
            .build(paint(&page.kit));
    }
    if page.story.starts_with("dialog-own-long") {
        let own = col().key("own").scroll(ScrollSpec {
            stick_bottom: false,
        });
        let own = own.child(el().key("all").h(900.0));
        let dialog = match page.story {
            "dialog-own-long-words" => dialog.words("It is called this everywhere."),
            _ => dialog,
        };
        return dialog.plain(own, "own").build(paint(&page.kit));
    }
    if page.story == "dialog-list" {
        let scrolls = |key: &'static str| {
            col().key(key).scroll(ScrollSpec {
                stick_bottom: false,
            })
        };
        let rows = col().key("rows").h(600.0);
        let row = el().key("row").h(20.0).focusable(true);
        let list = scrolls("list").h(60.0).child(rows.child(row));
        let all = col()
            .key("all")
            .child(el().key("field").h(40.0).focusable(true));
        let own = scrolls("own").child(all.child(list).child(el().key("last").h(200.0)));
        return dialog.untitled().plain(own, "own").build(paint(&page.kit));
    }
    if page.story.starts_with("dialog-act") {
        let act = Act::new("yes", "Delete", |page: &mut Page, _: &mut Tx| {
            page.done.push("yes");
        });
        let inside = el().key("inside").h(40.0);
        let (inside, dialog) = match page.story {
            "dialog-act-cross" => (inside, dialog.cross("cross", &DOT)),
            "dialog-act-field" => {
                let no = button(page, "no", "Cancel", Variant::Secondary);
                (inside.focusable(true).autofocus(), dialog.foot([no]))
            }
            // As the kit builds a field: a frame that takes no keyboard, and the field in it.
            "dialog-act-framed" => {
                let no = button(page, "no", "Cancel", Variant::Secondary);
                let field = el().key("field").h(40.0).focusable(true);
                let frame = col().key("inside").child(field);
                (frame.autofocus(), dialog.foot([no]).begins_in_body())
            }
            _ => (inside, dialog),
        };
        let dialog = dialog.body([inside]).act(act);
        return dialog.build(paint(&page.kit));
    }
    if page.story == "dialog-late" {
        let dialog = match page.error {
            Some(words) => dialog.words(words).error(Some(words.to_owned())),
            None => dialog,
        };
        return dialog
            .body([el().key("inside").h(40.0).focusable(true)])
            .foot([button(page, "no", "Cancel", Variant::Secondary)])
            .build(paint(&page.kit));
    }
    if page.story == "dialog-at-cross" {
        let more = button(page, "yes", "Set price", Variant::Secondary);
        let dialog = dialog.foot([more]).cross("cross", &DOT);
        return dialog.begins_at_cross().build(paint(&page.kit));
    }
    if page.story == "dialog-crossed" {
        let crossed = |page: &mut Page| {
            page.done.push("cross");
            page.open = false;
        };
        let dialog = dialog.cross("cross", &DOT).cross_does(crossed);
        return dialog.build(paint(&page.kit));
    }
    if page.story == "dialog-in-page" {
        let save = button(page, "save", "I understand", Variant::Default);
        return dialog
            .words("It is called this everywhere.")
            .body([el().key("inside").h(40.0)])
            .foot([save])
            .in_page(paint(&page.kit));
    }
    if page.story == "dialog-words" {
        return dialog
            .words(LONG.repeat(12))
            .foot([button(page, "save", "Save", Variant::Default)])
            .build(paint(&page.kit));
    }
    let high = if page.story == "dialog-long" {
        1500.0
    } else {
        60.0
    };
    let inside = col().key("inside").h(high).child(el().grow(1.0));
    let dialog = if page.story == "dialog-bare" {
        dialog.bare()
    } else {
        dialog
    };
    let foot = (page.story != "dialog-plain").then(|| {
        [
            button(page, "no", "Cancel", Variant::Outline),
            button(page, "save", "Save", Variant::Default),
        ]
    });
    dialog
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
    // As in the app: what opens a dialog can have the key of its card.
    let named = (page.story == "dialog-list").then(|| {
        let named = el().key("card").role("button").label("Open");
        named.h(20.0)
    });
    let window = col().w_full().h_full().child(open);
    let window = window.children(named).child(behind);
    let window = window.children(under);
    let count = el().key(format!("open-{}", dialog::open().cards));
    let came = el().key(format!("came-{}", dialog::open().came));
    let window = window.child(count.absolute(0.0, 0.0));
    let window = window.child(came.absolute(0.0, 0.0));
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
        alone: false,
        over: "over",
        card: "card",
        title: "Delete it?",
        busy: false,
        error: None,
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
            let words = numbers(&said["words"]["box"]);
            near(&what("the words"), &inside("card-words")[..2], &words[..2]);
            // The words scroll with what is under them, and the web's do not: where it ends is held.
            let [_, y, _, high] = inside("card-body");
            if story.starts_with("question") {
                let end = words[1] + words[3] + values::DIALOG_PAD;
                near(&what("what scrolls"), &[y + high], &[end]);
            } else {
                let body = numbers(&said["body"]);
                near(&what("what scrolls"), &[y + high], &[body[1] + body[3]]);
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

/// Without the line its buttons stand nearer to what is over them.
#[test]
fn a_foot_without_a_line_stands_nearer() {
    let over_and_under = |story| {
        let mut runtime = window(story, [800.0, 600.0]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        let [_, last, _, high] = rect(&runtime, "last");
        let [_, save, _, tall] = rect(&runtime, "save");
        let [_, card, _, all] = rect(&runtime, "card");
        [save - last - high, card + all - save - tall]
    };
    let line = 1.0;
    near(
        "over and under the buttons",
        &over_and_under("dialog"),
        &[
            values::DIALOG_PAD + line + values::DIALOG_FOOT,
            values::DIALOG_FOOT,
        ],
    );
    near(
        "over and under those without a line",
        &over_and_under("dialog-bare"),
        &[
            values::DIALOG_BARE_UNDER + values::DIALOG_BARE_OVER,
            values::DIALOG_PAD,
        ],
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
fn a_long_heading_can_be_read_to_its_end_in_the_lowest_window() {
    let title = "The previous request may already be running. Check its thread first. Allow another \
                 send that could create a duplicate thread, with everything that belongs to it?";
    for story in ["question", "question-long"] {
        let mut runtime = window(story, [400.0, 130.0]);
        runtime.update(|page, _| page.title = title);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        let heading = |runtime: &Runtime<Page>| {
            let mut all = runtime.elements().into_iter();
            let found = all.find(|one| one.text.as_deref() == Some(title));
            found.expect("the heading").rect
        };
        let [_, top, _, high] = rect(&runtime, "card-body");
        let no = rect(&runtime, "no");
        assert!(top + high <= no[1], "{story}: it runs under the buttons");
        assert!(no[1] + no[3] <= 130.0, "{story}: {no:?}");
        let [_, y, _, lines] = heading(&runtime);
        assert!(lines >= 60.0, "{story}: it has {lines}");
        assert!(
            y >= top && y + 20.0 <= top + high,
            "{story}: its first line"
        );
        let mut last = false;
        for _ in 0..200 {
            press(&mut runtime, Key::PageDown);
            let [_, y, _, lines] = heading(&runtime);
            last |= y + lines <= top + high && y + lines > top;
        }
        assert!(last, "{story}: its last line is never seen");
    }
}

#[test]
fn a_dialog_with_long_words_scrolls_them_and_keeps_its_heading() {
    let mut runtime = window("dialog-words", [480.0, 240.0]);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    let [_, top, _, high] = rect(&runtime, "card-body");
    assert!(top + high <= rect(&runtime, "save")[1]);
    let before = rect(&runtime, "card-words");
    assert!(before[3] > high, "they fit");
    for _ in 0..80 {
        press(&mut runtime, Key::PageDown);
    }
    let [_, y, _, long] = rect(&runtime, "card-words");
    assert!(y < before[1] && y + long <= top + high, "{y} and {long}");
}

#[test]
fn a_dialog_can_have_a_body_of_its_own_and_no_heading() {
    let mut runtime = window("dialog-own", [800.0, 600.0]);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    let card = rect(&runtime, "card");
    let own = rect(&runtime, "own");
    // From edge to edge, inside the line around the card.
    assert_eq!(
        [own[0], own[1], own[2]],
        [card[0] + 1.0, card[1] + 1.0, card[2] - 2.0]
    );
    let named = element(&runtime, "card").and_then(|one| one.accessible_name);
    assert_eq!(named.as_deref(), Some("Rename it"));
    let drawn = |one: &ElementInfo| one.text.as_deref() == Some("Rename it");
    assert!(!runtime.elements().iter().any(drawn));
    let left = rect(&runtime, "left");
    assert_eq!(left[0], card[0] + 1.0 + values::DIALOG_PAD);
    // What deletes there has the guard of a question.
    let yes = middle(rect(&runtime, "yes"));
    assert!(yes[0] > rect(&runtime, "no")[0]);
    press(&mut runtime, Key::Escape);
    pass(&mut runtime, 0.5);
    open(&mut runtime);
    tap(&mut runtime, yes);
    assert_eq!(runtime.state.done, ["close"]);
    pass(&mut runtime, 0.6);
    tap(&mut runtime, yes);
    assert_eq!(runtime.state.done, ["close", "yes"]);
}

#[test]
fn a_body_of_its_own_does_not_push_against_the_heading_when_it_is_long() {
    for high in [1200.0, 600.0, 240.0] {
        let mut runtime = window("dialog-own-long", [800.0, high]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        let heading = values::DIALOG_PAD + values::DIALOG_TITLE_LINE;
        let under = heading + values::DIALOG_UNDER + values::DIALOG_OVER;
        let [_, top, _, _] = rect(&runtime, "card");
        let own = rect(&runtime, "own");
        assert_eq!(own[1], top + 1.0 + under, "in a window {high} high");
        assert!(own[1] + own[3] <= high, "it ends in the window");
    }
}

/// The words under the heading are all there, with the air under them, also when the body is long.
#[test]
fn a_long_body_of_its_own_does_not_cut_the_words_under_the_heading() {
    let over = |high: f32| {
        let mut runtime = window("dialog-own-long-words", [800.0, high]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        let own = rect(&runtime, "own");
        assert!(
            own[3] > 0.0,
            "something of it is seen in a window {high} high"
        );
        assert!(own[1] + own[3] <= high, "it ends in the window");
        own[1] - rect(&runtime, "card")[1]
    };
    let words = values::DIALOG_GAP + values::DIALOG_WORDS_LINE;
    let heading = values::DIALOG_PAD + values::DIALOG_TITLE_LINE;
    let under = heading + words + values::DIALOG_UNDER + values::DIALOG_OVER;
    for high in [1200.0, 600.0, 320.0, 240.0] {
        let over = over(high);
        assert!(
            (over - 1.0 - under).abs() < 0.5,
            "{over} in a window {high} high"
        );
    }
}

/// A form of the app with a list in it that scrolls by itself.
#[test]
fn page_down_moves_the_list_the_keyboard_is_in_and_else_what_has_more() {
    // Where the keyboard is, how high the window is, and which of the two moves: the list, the whole.
    for (at, high, list, whole) in [
        ("row", 600.0, true, false),
        ("field", 600.0, true, false),
        ("row", 200.0, true, false),
        ("field", 200.0, false, true),
    ] {
        let mut runtime = window("dialog-list", [800.0, high]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        runtime.update(move |_, tx| tx.focus(at, true));
        pass(&mut runtime, 0.5);
        let from = |runtime: &Runtime<Page>| {
            let whole = rect(runtime, "all")[1];
            [rect(runtime, "rows")[1] - whole, whole]
        };
        let before = from(&runtime);
        let behind = rect(&runtime, "behind-inside");
        press(&mut runtime, Key::PageDown);
        pass(&mut runtime, 0.5);
        let after = from(&runtime);
        let moved = [after[0] < before[0] - 1.0, after[1] < before[1] - 1.0];
        assert_eq!(
            moved,
            [list, whole],
            "{at} in {high}: {before:?}, {after:?}"
        );
        assert_eq!(rect(&runtime, "behind-inside"), behind);
        // At the end of the list the whole goes on, and all of it is reached.
        for _ in 0..80 {
            press(&mut runtime, Key::PageDown);
        }
        pass(&mut runtime, 0.5);
        let [_, top, _, tall] = rect(&runtime, "own");
        let [_, y, _, last] = rect(&runtime, "last");
        assert!(y + last <= top + tall + 1.0, "{at} in {high}: {y}, {last}");
    }
}

#[test]
fn a_sign_stands_before_the_first_line_of_the_heading() {
    let sign = |title: &'static str| {
        let mut runtime = window("question-sign", [800.0, 600.0]);
        runtime.state.title = title;
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        let mut all = runtime.elements().into_iter();
        let words = all.find(|one| one.text.as_deref() == Some(title));
        let [x, y, ..] = rect(&runtime, "card");
        let [left, top, wide, high] = rect(&runtime, "sign");
        let words = words.expect("the heading").rect;
        assert!(words[0] >= left + wide + 8.0, "{words:?} beside {left}");
        ([left - x, top + high / 2.0 - y], words[3])
    };
    let line = values::DIALOG_TITLE_LINE;
    let inside = 1.0 + values::DIALOG_PAD;
    let (place, one) = sign("Delete it?");
    assert!((place[0] - inside).abs() < 0.5, "{place:?}");
    assert!((place[1] - inside - line / 2.0).abs() < 1.0, "{place:?}");
    // It stays there however long the heading is.
    let (long, several) = sign(
        "Delete the notes on the lamp, the wick and the fog signal of the second lighthouse, and \
         what was written about them since?",
    );
    assert!(several > one, "{several} and {one}");
    assert!((long[1] - place[1]).abs() < 0.5, "{long:?} and {place:?}");
}

#[test]
fn a_question_that_shows_a_bar_has_it_where_not_all_of_it_fits() {
    let mut runtime = window("question-bar", [400.0, 240.0]);
    runtime.state.times = 60;
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    let [left, top, wide, high] = rect(&runtime, "card-body");
    let [x, y, thick, long] = rect(&runtime, "thumb");
    assert!(thick > 0.0 && long > 0.0 && long < high, "{thick}, {long}");
    assert!(x >= left && x + thick <= left + wide);
    assert!(y >= top && y + long <= top + high);
    // The keys still move it, and the bar goes along.
    press(&mut runtime, Key::PageDown);
    pass(&mut runtime, 1.0);
    assert!(rect(&runtime, "thumb")[1] > y);

    let mut runtime = window("question", [400.0, 240.0]);
    runtime.state.times = 60;
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    assert!(element(&runtime, "thumb").is_none(), "only where asked for");
}

/// The fade alone is not seen where a piece ends just at the buttons.
#[test]
fn a_dialog_without_a_line_has_a_bar_where_not_all_of_it_fits() {
    let has_a_bar = |story, high| {
        let mut runtime = window(story, [400.0, high]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        // Where all fits it is there too, with no height.
        element(&runtime, "thumb").is_some_and(|thumb| thumb.rect[3] > 0.0)
    };
    assert!(has_a_bar("dialog-bare", 200.0));
    assert!(!has_a_bar("dialog-bare", 600.0), "all of it fits");
    assert!(!has_a_bar("dialog", 200.0), "the line says it");
}

/// Rune names what has no key by its place among the others: a field that gets another name loses
/// the caret, and a button the press that is under way.
#[test]
fn what_is_in_a_dialog_keeps_its_place_when_words_and_an_error_come() {
    for (story, keys) in [
        ("dialog-late", vec!["inside", "no"]),
        ("dialog-own", vec!["own", "no", "yes"]),
        ("question-more", vec!["more", "no", "yes"]),
    ] {
        let mut runtime = window(story, [800.0, 600.0]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        let places = |runtime: &Runtime<Page>| {
            let place = |key: &&str| element(runtime, key).map(|one| one.path);
            keys.iter().map(place).collect::<Vec<_>>()
        };
        let before = places(&runtime);
        assert!(before.iter().all(Option::is_some), "{story}: {before:?}");
        runtime.update(|page, _| page.error = Some("It did not work."));
        pass(&mut runtime, 1.0);
        assert_eq!(places(&runtime), before, "{story}");
    }
}

/// It is a part of its page: nothing lies over what is beside it, and the page has the keys.
#[test]
fn a_dialog_in_its_page_looks_the_same_and_holds_nothing() {
    let mut runtime = window("dialog-in-page", [600.0, 400.0]);
    open(&mut runtime);
    assert!(element(&runtime, "over").is_none());
    let card = element(&runtime, "card").expect("the card");
    assert_eq!(card.role, "dialog");
    assert_eq!(card.rect[2], values::DIALOG_WIDE);
    press(&mut runtime, Key::Escape);
    assert!(runtime.state.done.is_empty(), "Escape is the page's");
    let mut reached = Vec::new();
    for _ in 0..4 {
        press(&mut runtime, Key::Tab);
        reached.extend(focused(&runtime));
    }
    for stop in ["open", "save"] {
        assert!(reached.iter().any(|one| one.ends_with(stop)), "{reached:?}");
    }
    runtime.click("save");
    assert_eq!(runtime.state.done, ["save"]);
}

#[test]
fn the_window_knows_how_many_cards_are_open_over_it() {
    for (story, count) in [("dialog", 1), ("question", 1), ("dialog-in-page", 0)] {
        let mut runtime = window(story, [800.0, 600.0]);
        assert!(element(&runtime, "open-0").is_some(), "{story}");
        open(&mut runtime);
        runtime.frame(FRAME);
        let key = format!("open-{count}");
        assert!(element(&runtime, &key).is_some(), "{story}");
        runtime.update(|page, _| page.open = false);
        runtime.frame(FRAME);
        runtime.frame(FRAME);
        assert!(element(&runtime, "open-0").is_some(), "{story}");
    }
}

/// One question is answered and the next is there at once: as many are open as before.
#[test]
fn the_window_knows_a_card_that_took_the_place_of_another() {
    let mut runtime = window("question", [800.0, 600.0]);
    open(&mut runtime);
    runtime.frame(FRAME);
    assert!(element(&runtime, "open-1").is_some() && element(&runtime, "came-1").is_some());
    runtime.update(|page, _| page.over = "over-next");
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    assert!(element(&runtime, "open-1").is_some() && element(&runtime, "came-2").is_some());
    // Or on the same ground.
    runtime.update(|page, _| page.card = "card-next");
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    assert!(element(&runtime, "open-1").is_some() && element(&runtime, "came-3").is_some());
}

#[test]
fn a_cross_can_do_something_else_than_escape() {
    let mut runtime = window("dialog-crossed", [800.0, 600.0]);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    let cross = middle(rect(&runtime, "cross"));
    go_to(&mut runtime, cross);
    tap(&mut runtime, cross);
    assert_eq!(runtime.state.done, ["cross"]);
    pass(&mut runtime, 1.0);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    press(&mut runtime, Key::Escape);
    assert_eq!(runtime.state.done, ["cross", "close"]);
}

#[test]
fn a_question_at_work_is_not_pressed_and_says_what_went_wrong() {
    let mut runtime = window("question-more", [800.0, 600.0]);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    let yes = middle(rect(&runtime, "yes"));
    assert!(rect(&runtime, "more")[1] > rect(&runtime, "card-words")[1]);
    runtime.update(|page, _| page.busy = true);
    pass(&mut runtime, 1.0);
    go_to(&mut runtime, yes);
    tap(&mut runtime, yes);
    press(&mut runtime, Key::Tab);
    press(&mut runtime, Key::Enter);
    assert!(!runtime.state.done.contains(&"yes"));
    let mut runtime = window("question-more", [800.0, 600.0]);
    runtime.update(|page, _| page.busy = true);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    // It failed, and can be pressed again: not by the hand that waited there.
    runtime.pointer_move(yes[0], yes[1]);
    runtime.frame(FRAME);
    runtime.update(|page, _| page.busy = false);
    pass(&mut runtime, 0.1);
    tap(&mut runtime, yes);
    assert!(runtime.state.done.is_empty(), "it has only just become one");
    pass(&mut runtime, 0.6);
    tap(&mut runtime, yes);
    assert_eq!(runtime.state.done, ["yes"]);
    runtime.update(|page, _| page.error = Some("It is in use."));
    runtime.frame(FRAME);
    let error = rect(&runtime, "card-error");
    let more = rect(&runtime, "more");
    assert!(error[1] >= more[1] + more[3]);
    assert!(error[1] + error[3] <= rect(&runtime, "yes")[1]);
}

/// As the web has it before an update. What deletes, what cannot be pressed and what comes by itself
/// never have the keyboard first.
#[test]
fn a_question_can_begin_at_an_act_that_takes_nothing_away() {
    for (story, may, alone, first) in [
        ("question-act", true, false, "yes"),
        ("question-act", false, false, "no"),
        ("question-act", true, true, "no"),
        ("question-act-deletes", true, false, "no"),
        ("question", true, false, "no"),
    ] {
        let mut runtime = window(story, [800.0, 600.0]);
        runtime.update(|page, _| (page.may, page.alone) = (may, alone));
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        let what = format!("{story}, {may}, {alone}");
        assert_eq!(focused(&runtime).as_deref(), Some(first), "{what}");
        press(&mut runtime, Key::Enter);
        assert_eq!(runtime.state.done, [first], "{what}");
    }
}

/// The hand is on its way to something else, and somebody writes, when the question comes.
/// While a yes is on its way that cannot be stopped.
#[test]
fn a_question_that_is_held_dims_no_and_leaves_it_the_keyboard() {
    let mut runtime = window("question-held", [800.0, 600.0]);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    let heads = |one: &ElementInfo| one.role == "heading";
    assert!(runtime.elements().iter().any(heads), "it has no heading");
    let no = middle(rect(&runtime, "no"));
    for held in [true, false] {
        runtime.update(|page, _| page.busy = held);
        pass(&mut runtime, 1.0);
        assert_eq!(element(&runtime, "no").map(|no| no.disabled), Some(held));
        assert_eq!(focused(&runtime).as_deref(), Some("no"));
        if held {
            press(&mut runtime, Key::Enter);
        }
        tap(&mut runtime, no);
        assert_eq!(runtime.state.open, held);
    }
}

#[test]
fn a_question_that_comes_by_itself_is_not_answered_by_what_goes_on() {
    let alone = || {
        let mut runtime = window("question", [800.0, 600.0]);
        runtime.update(|page, _| (page.alone, page.open) = (true, true));
        runtime.frame(FRAME);
        runtime
    };
    let spots = {
        let mut runtime = alone();
        pass(&mut runtime, 1.0);
        ["yes", "no"].map(|key| middle(rect(&runtime, key)))
    };
    for (key, at) in ["yes", "no"].into_iter().zip(spots) {
        let mut runtime = alone();
        pass(&mut runtime, 0.1);
        go_to(&mut runtime, at);
        for _ in 0..2 {
            pass(&mut runtime, 0.2);
            tap(&mut runtime, at);
            assert!(
                runtime.state.done.is_empty(),
                "{key}: the hand that went by"
            );
        }
        pass(&mut runtime, 0.5);
        tap(&mut runtime, at);
        assert_eq!(runtime.state.done, [key]);
    }
    for key in [Key::Enter, Key::Text(" ".into()), Key::Escape] {
        let mut runtime = alone();
        pass(&mut runtime, 0.4);
        press(&mut runtime, key.clone());
        assert!(runtime.state.done.is_empty(), "{key:?} at once");
        pass(&mut runtime, 0.4);
        press(&mut runtime, key.clone());
        assert_eq!(runtime.state.done.len(), 1, "{key:?} later");
    }
    // A word that goes on for longer than the wait, and the space behind it.
    let mut runtime = alone();
    for letter in "lighthouse".chars() {
        press(&mut runtime, Key::Text(letter.to_string()));
        pass(&mut runtime, 0.15);
    }
    press(&mut runtime, Key::Text(" ".into()));
    assert!(runtime.state.done.is_empty(), "a word answers");
}

/// A press that came too early was not one, and does not turn the next word into one either.
#[test]
fn a_press_that_is_not_heard_leaves_the_keyboard_at_no() {
    for (story, alone) in [
        ("question", true),
        ("question", false),
        ("dialog-own", false),
    ] {
        let mut runtime = window(story, [800.0, 600.0]);
        runtime.update(|page, _| (page.alone, page.open) = (alone, true));
        runtime.frame(FRAME);
        pass(&mut runtime, 0.3);
        let at = middle(rect(&runtime, "yes"));
        tap(&mut runtime, at);
        assert!(runtime.state.done.is_empty(), "{story}: it is early");
        assert_eq!(focused(&runtime).as_deref(), Some("no"), "{story}");
        pass(&mut runtime, 0.6);
        for key in ["o", "k", " "] {
            press(&mut runtime, Key::Text(key.into()));
        }
        press(&mut runtime, Key::Enter);
        assert!(!runtime.state.done.contains(&"yes"), "{story}: {alone}");
    }
}

#[test]
fn a_dialog_that_deletes_opens_with_the_keyboard_at_no() {
    for (story, at) in [
        ("dialog-own", "no"),
        ("dialog-act-cross", "cross"),
        ("dialog-act-field", "inside"),
        ("dialog-act-framed", "field"),
        ("dialog-act", "card-start"),
        ("dialog-at-cross", "cross"),
    ] {
        let mut runtime = window(story, [800.0, 600.0]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        assert_eq!(focused(&runtime).as_deref(), Some(at), "{story}");
        press(&mut runtime, Key::Text(" ".into()));
        press(&mut runtime, Key::Enter);
        assert!(!runtime.state.done.contains(&"yes"), "{story}");
    }
}

/// Nobody went to the cross that the keyboard begins at: no hint pops up over it. Any other says
/// to the pointer what it does.
#[test]
fn a_cross_the_keyboard_begins_at_opens_without_a_hint() {
    for (story, hint) in [
        ("dialog-act-cross", None),
        ("dialog-at-cross", None),
        ("dialog-crossed", Some("Close")),
    ] {
        let mut runtime = window(story, [800.0, 600.0]);
        open(&mut runtime);
        pass(&mut runtime, 1.0);
        let cross = element(&runtime, "cross").expect("a cross");
        let help = cross.help.as_deref().filter(|help| !help.is_empty());
        assert_eq!(help, hint, "{story}");
        assert_eq!(cross.accessible_name.as_deref(), Some("Close"), "{story}");
        if hint.is_none() {
            press(&mut runtime, Key::Tab);
            let back = Mods {
                shift: true,
                ..Mods::default()
            };
            runtime.key(KeyEvent {
                key: Key::Tab,
                mods: back,
            });
            pass(&mut runtime, 1.0);
            assert!(runtime.help_tooltip().is_none(), "{story}");
        }
    }
}

/// As the next thread's question comes in the frame in which the one before is answered.
#[test]
fn another_question_in_the_same_frame_begins_anew() {
    let mut runtime = window("question", [800.0, 600.0]);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    let at = middle(rect(&runtime, "yes"));
    go_to(&mut runtime, at);
    runtime.update(|page, _| page.over = "over:next");
    pass(&mut runtime, 0.1);
    tap(&mut runtime, at);
    assert!(runtime.state.done.is_empty(), "it was meant for the first");
    pass(&mut runtime, 1.0);
    tap(&mut runtime, at);
    assert_eq!(runtime.state.done, ["yes"]);
}

#[test]
fn what_went_wrong_comes_into_sight_in_a_low_window() {
    let mut runtime = window("question-more", [400.0, 200.0]);
    runtime.update(|page, _| page.times = 12);
    open(&mut runtime);
    pass(&mut runtime, 1.0);
    for error in ["It is in use.", "It is still in use."] {
        runtime.update(|page, _| page.error = Some(error));
        runtime.frame(FRAME);
        pass(&mut runtime, 1.0);
        let [_, top, _, high] = rect(&runtime, "card-body");
        let [_, y, _, line] = rect(&runtime, "card-error");
        assert!(y >= top && y + line <= top + high + 0.5, "{error}: {y}");
        for _ in 0..20 {
            press(&mut runtime, Key::PageUp);
        }
        pass(&mut runtime, 1.0);
        assert!(rect(&runtime, "card-error")[1] > top + high, "{error}");
    }
}

#[test]
fn a_double_click_on_an_act_that_stays_is_one_press() {
    let mut runtime = window("question", [800.0, 600.0]);
    open(&mut runtime);
    let at = middle(rect(&runtime, "yes"));
    pass(&mut runtime, 0.3);
    go_to(&mut runtime, at);
    tap(&mut runtime, at);
    assert_eq!(runtime.state.done, ["yes"]);
    pass(&mut runtime, 0.2);
    tap(&mut runtime, at);
    assert_eq!(runtime.state.done, ["yes"], "it acts twice");
    pass(&mut runtime, 0.6);
    tap(&mut runtime, at);
    assert_eq!(runtime.state.done, ["yes", "yes"]);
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
