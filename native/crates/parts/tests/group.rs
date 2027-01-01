//! A group of the settings: where its heading, its words, what is at its right and its card stand,
//! with room and without. The numbers are the web app's own, which `part-values` reads.

use rune::{App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Runtime, col, el, row, text};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::group::{self, Group};
use talia_native_parts::{Paint, select, values};

const LONG: &str = "Everything about the lighthouse and the harbour that is kept on this machine";

struct Page {
    kit: Kit,
    title: &'static str,
    words: bool,
    actions: usize,
    open: bool,
}

fn paint(page: &Page) -> Paint<'_> {
    let ink = Color::srgb_u8(20, 20, 20);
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
    let paint = paint(page);
    let rows = ["one", "two"].map(|key| {
        row()
            .key(key)
            .px(values::GROUP_WIDE)
            .py(values::GROUP_HIGH)
            .child(text(key))
    });
    let card = group::card(paint, rows).key("card");
    let actions = (0..page.actions).map(|at| el().key(format!("act-{at}")).size(120.0, 28.0));
    let mut group = Group::new(page.title, card).actions(actions);
    if page.words {
        group = group.words(paint, "What it is for");
    }
    col()
        .w_full()
        .child(group.build(paint).key("group"))
        .child(select::outlined(paint, "Whole", page.open, false).key("select"))
        .child(select::outlined(paint, "Whole", false, true).key("select-off"))
}

fn window(wide: f32, title: &'static str, words: bool, actions: usize) -> Runtime<Page> {
    let spec = AppSpec::new("group", (wide, 600.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || Page {
        kit: Kit::from_palette(PaletteSeed {
            bg: Color::WHITE,
            fg: Color::BLACK,
            accent: Color::BLACK,
        }),
        title,
        words,
        actions,
        open: false,
    });
    let mut runtime = host.headless_runtime((wide, 600.0), Env::new(false, 1.0));
    rest(&mut runtime);
    runtime
}

fn rest(runtime: &mut Runtime<Page>) {
    for _ in 0..90 {
        if !runtime.frame(1.0 / 60.0) && runtime.next_wake().is_none() {
            return;
        }
    }
    panic!("it never comes to rest");
}

fn found(runtime: &Runtime<Page>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key}"))
}

fn heading(runtime: &Runtime<Page>) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.role == "heading").expect("a heading")
}

#[track_caller]
fn near(is: f32, should: f32) {
    assert!((is - should).abs() < 0.51, "{is} instead of {should}");
}

fn foot(rect: [f32; 4]) -> f32 {
    rect[1] + rect[3]
}

fn right(rect: [f32; 4]) -> f32 {
    rect[0] + rect[2]
}

#[test]
fn the_heading_begins_where_the_card_does_and_stands_right_over_it() {
    let runtime = window(600.0, "Voice", false, 0);
    let (heading, card) = (heading(&runtime), found(&runtime, "card"));
    near(heading.rect[0], card.rect[0]);
    near(card.rect[1] - foot(heading.rect), values::GROUP_GAP);
    near(card.radius, values::CARD);
    let style = heading.text_style.expect("its style");
    near(style.size, values::GROUP_TITLE);
    near(style.weight, values::STRONG);
}

#[test]
fn words_stand_between_the_heading_and_the_card() {
    let runtime = window(600.0, "Voice", true, 0);
    let all = runtime.elements();
    let words = { all.iter() }
        .find(|one| one.text.as_deref() == Some("What it is for"))
        .expect("the words");
    let (heading, card) = (heading(&runtime), found(&runtime, "card"));
    near(words.rect[0], card.rect[0]);
    near(words.rect[1] - foot(heading.rect), values::GROUP_UNDER);
    near(card.rect[1] - foot(words.rect), values::GROUP_GAP);
}

#[test]
fn between_two_rows_is_a_line_and_none_over_the_first() {
    let runtime = window(600.0, "Voice", false, 0);
    let (one, two) = (found(&runtime, "one"), found(&runtime, "two"));
    assert!(one.border_color.is_none(), "a line over the first");
    assert!(two.border_color.is_some(), "no line between them");
}

#[test]
fn what_is_done_with_it_is_at_its_right_and_goes_under_it_without_room() {
    let runtime = window(600.0, "Voice", false, 2);
    let card = found(&runtime, "card");
    near(right(found(&runtime, "act-1").rect), right(card.rect));
    let (heading_, act) = (heading(&runtime), found(&runtime, "act-0"));
    let middle = |rect: [f32; 4]| rect[1] + rect[3] / 2.0;
    near(middle(heading_.rect), middle(act.rect));

    // A long name in a narrow window: all of it is there, and so is every button.
    let runtime = window(260.0, LONG, false, 2);
    let (heading, card) = (heading(&runtime), found(&runtime, "card"));
    assert!(!heading.text_cut);
    let (rect, room) = (heading.rect, card.rect);
    assert!(
        rect[3] > 2.0 * values::GROUP_TITLE,
        "in one line: {rect:?} in {room:?}"
    );
    for key in ["act-0", "act-1"] {
        let act = found(&runtime, key);
        assert!(act.rect[1] >= foot(heading.rect), "{key} is on it");
        assert!(right(act.rect) <= right(card.rect) + 0.5, "{key} is cut");
        assert!(foot(act.rect) <= card.rect[1], "{key} is on the card");
    }
}

/// Else a press that is held while words or a button come would be lost (`still.rs` of the app).
#[test]
fn nothing_changes_its_place_when_words_or_buttons_come() {
    let mut runtime = window(600.0, "Voice", false, 1);
    let places =
        |runtime: &Runtime<Page>| ["act-0", "card", "one"].map(|key| found(runtime, key).path);
    let before = places(&runtime);
    runtime.update(|page, _| (page.words, page.actions) = (true, 2));
    rest(&mut runtime);
    assert_eq!(places(&runtime), before);
}

#[test]
fn the_select_of_the_settings_has_a_line_and_no_ground() {
    let mut runtime = window(600.0, "Voice", false, 0);
    for key in ["select", "select-off"] {
        let select = found(&runtime, key);
        assert!(select.border_color.is_some(), "{key} has no line");
        assert!(select.fill.a < 0.001, "{key} is filled");
        near(select.rect[3], values::CONTROL_HIGH);
        near(select.radius, values::CONTROL);
    }
    runtime.update(|page, _| page.open = true);
    rest(&mut runtime);
    assert!(found(&runtime, "select").fill.a > 0.001, "open shows");
}
