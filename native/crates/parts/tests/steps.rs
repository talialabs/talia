//! The steps of a window: their boxes and colours, what is read aloud, and where a press and the
//! keyboard go. What the looks are held against is measured on the web app's own in a browser:
//! `tests/web/steps.json`, written by `tools/parts-video/web-steps.mjs`.

use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Key, KeyEvent, Mods, Runtime, col,
};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::Paint;
use talia_native_parts::steps::{Inks, Step, steps};

const KEYS: [&str; 3] = ["one", "two", "three"];
const DONE: [u8; 3] = [0, 120, 20];
const NOW: [u8; 3] = [0, 40, 200];
const WORDS: [u8; 3] = [20, 20, 20];

fn web() -> Value {
    serde_json::from_str(include_str!("web/steps.json")).expect("the measured steps")
}

fn number(value: &Value) -> f32 {
    value.as_f64().unwrap_or_else(|| panic!("{value}")) as f32
}

fn color([r, g, b]: [u8; 3]) -> Color {
    Color::srgb_u8(r, g, b)
}

struct Page {
    kit: Kit,
    names: [&'static str; 3],
    now: usize,
    /// Those behind the present one cannot be gone to yet.
    in_order: bool,
    saving: bool,
    pressed: Vec<usize>,
}

fn paint(page: &Page) -> Paint<'_> {
    let ink = color(WORDS);
    Paint {
        kit: &page.kit,
        ground: Color::WHITE,
        raised: Color::WHITE,
        words: ink,
        muted: ink.alpha(0.6),
        line: ink.alpha(0.1),
        edge: ink.alpha(0.1),
        hover: ink.alpha(0.06),
        input: ink.alpha(0.2),
        red: ink,
        styled: false,
    }
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let inks = Inks {
        done: color(DONE),
        now: color(NOW),
    };
    let all = KEYS
        .iter()
        .zip(page.names)
        .enumerate()
        .map(|(at, (key, name))| {
            Step::new(*key, name)
                .chosen((at == 0).then(|| "Chosen".to_owned()))
                .disabled(page.in_order && at > page.now)
                .unavailable(page.saving)
                .on_press(move |page: &mut Page| {
                    page.pressed.push(at);
                    page.now = at;
                })
        });
    col()
        .w_full()
        .child(steps(paint(page), inks, "steps", page.now, all))
}

fn window(wide: f32, names: [&'static str; 3], in_order: bool) -> Runtime<Page> {
    let spec = AppSpec::new("steps", (wide, 300.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || Page {
        kit: Kit::from_palette(PaletteSeed {
            bg: Color::WHITE,
            fg: color(WORDS),
            accent: Color::srgb_u8(27, 78, 216),
        }),
        names,
        now: 1,
        in_order,
        saving: false,
        pressed: Vec::new(),
    });
    let mut runtime = host.headless_runtime((wide, 300.0), Env::new(false, 1.0));
    rest(&mut runtime);
    runtime
}

fn rest(runtime: &mut Runtime<Page>) {
    for _ in 0..30 {
        runtime.frame(1.0 / 60.0);
    }
}

fn usual() -> Runtime<Page> {
    window(600.0, ["First", "Second", "Third"], false)
}

fn found(runtime: &Runtime<Page>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key}"))
}

/// What is in the step of this key, in the order of the tree.
fn inside(runtime: &Runtime<Page>, key: &str) -> Vec<ElementInfo> {
    let path = format!("{}/", found(runtime, key).path);
    let all = runtime.elements().into_iter();
    all.filter(|one| one.path.starts_with(&path)).collect()
}

fn words(runtime: &Runtime<Page>, key: &str, said: &str) -> ElementInfo {
    let mut all = inside(runtime, key).into_iter();
    all.find(|one| one.text.as_deref() == Some(said))
        .unwrap_or_else(|| panic!("{said} in {key}"))
}

fn stroke(runtime: &mut Runtime<Page>, key: Key) {
    runtime.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rest(runtime);
}

#[track_caller]
fn near(is: f32, should: f32) {
    assert!((is - should).abs() < 0.51, "{is} instead of {should}");
}

fn right(rect: [f32; 4]) -> f32 {
    rect[0] + rect[2]
}

#[test]
fn the_boxes_are_the_web_apps() {
    let (web, runtime) = (web(), usual());
    let web = &web["boxes"];
    let (one, two) = (found(&runtime, "one"), found(&runtime, "two"));
    near(two.rect[3], number(&web["high"]));
    near(two.rect[0] - right(one.rect), number(&web["between"]));
    near(two.radius, number(&web["high"]) / 2.0);
    let circle = &inside(&runtime, "two")[0];
    near(circle.rect[2], number(&web["sign"]));
    near(circle.rect[3], number(&web["sign"]));
    near(circle.rect[0] - two.rect[0], number(&web["left"]));
    let name = words(&runtime, "two", "Second");
    near(name.rect[0] - right(circle.rect), number(&web["gap"]));
    near(right(two.rect) - right(name.rect), number(&web["right"]));
    for (one, want) in [
        (name, &web["words"]),
        (words(&runtime, "two", "2"), &web["number"]),
    ] {
        let style = one.text_style.expect("its style");
        near(style.size, number(&want["size"]));
        near(style.weight, number(&want["weight"]));
    }
    // The tick stands in the middle of the circle of the one that is done.
    let circle = &inside(&runtime, "one")[0];
    let tick = &inside(&runtime, "one")[1];
    near(tick.rect[2], number(&web["tick"]));
    near(
        tick.rect[0] + tick.rect[2] / 2.0,
        circle.rect[0] + circle.rect[2] / 2.0,
    );
}

#[test]
fn the_circles_have_as_much_of_their_colour_as_the_web_apps() {
    let (web, runtime) = (web(), usual());
    for (key, name, ink) in [
        ("one", "done", DONE),
        ("two", "now", NOW),
        ("three", "later", WORDS),
    ] {
        for theme in ["light", "dark"] {
            let share = number(&web[theme][name]["ground"][3]);
            let is = inside(&runtime, key)[0].fill;
            assert!((is.a - share).abs() < 0.01, "{key}: {is:?}, not {share}");
            assert_eq!(is.alpha(1.0), color(ink), "{key}");
        }
    }
    // Only the present one has a line.
    for (key, line) in [("one", false), ("two", true), ("three", false)] {
        assert_eq!(found(&runtime, key).border_color.is_some(), line, "{key}");
    }
}

#[test]
fn what_is_read_aloud_says_which_of_how_many_and_what_was_chosen() {
    let runtime = usual();
    let said = KEYS.map(|key| found(&runtime, key).label.expect("a name"));
    assert_eq!(
        said,
        [
            "First, step 1 of 3, Chosen",
            "Second, step 2 of 3",
            "Third, step 3 of 3"
        ]
    );
    assert_eq!(
        found(&runtime, "steps").label.as_deref(),
        web()["said"]["list"].as_str()
    );
    let tree = runtime.accessibility_tree();
    let present: Vec<_> = { tree.nodes.iter() }
        .filter(|(_, node)| node.aria_current().is_some())
        .filter_map(|(_, node)| node.author_id())
        .collect();
    assert_eq!(present, ["two"]);
}

#[test]
fn a_press_goes_to_every_other_one() {
    let mut runtime = usual();
    for key in ["two", "three", "three", "one"] {
        runtime.click(key);
        rest(&mut runtime);
    }
    assert_eq!(
        runtime.state.pressed,
        [2, 0],
        "the present one does nothing"
    );
}

#[test]
fn the_keyboard_goes_there_and_stays_on_it() {
    let mut runtime = usual();
    for (key, stroke_) in [("one", Key::Enter), ("three", Key::Text(" ".into()))] {
        runtime.update(move |_, tx| tx.focus(key, true));
        rest(&mut runtime);
        stroke(&mut runtime, stroke_);
        assert!(found(&runtime, key).focused, "{key}");
    }
    assert_eq!(runtime.state.pressed, [0, 2]);
}

#[test]
fn one_that_is_not_reached_yet_takes_neither_press_nor_keyboard() {
    let mut runtime = window(600.0, ["First", "Second", "Third"], true);
    runtime.click("three");
    rest(&mut runtime);
    assert_eq!(runtime.state.pressed, Vec::<usize>::new());
    assert!(!found(&runtime, "three").focusable);
    assert!(found(&runtime, "one").focusable);
}

#[test]
fn while_something_is_saved_nothing_is_pressed_and_the_keyboard_stays() {
    let mut runtime = usual();
    runtime.update(|page, tx| {
        page.saving = true;
        tx.focus("one", true);
    });
    rest(&mut runtime);
    stroke(&mut runtime, Key::Enter);
    assert!(found(&runtime, "one").focused);
    runtime.click("three");
    rest(&mut runtime);
    assert_eq!(runtime.state.pressed, Vec::<usize>::new());
}

#[test]
fn without_room_a_step_goes_on_to_the_next_line_and_no_name_is_cut() {
    let names = ["Choose the harbour", "Name the lamp", "Sign in"];
    let runtime = window(240.0, names, false);
    let [one, two, three] = KEYS.map(|key| found(&runtime, key).rect);
    assert!(two[1] >= one[1] + one[3], "{two:?} beside {one:?}");
    near(two[1], three[1]);
    for (key, name) in KEYS.into_iter().zip(names) {
        assert!(!words(&runtime, key, name).text_cut, "{name}");
        assert!(right(found(&runtime, key).rect) <= 240.5, "{name}");
    }
}
