//! What stands where there is nothing: where its sign, its words, its buttons and its tiles are, with
//! room and without. The numbers are the web app's own, which `part-values` reads.

use rune::{App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Runtime, col, el};
use rune_kit::{Kit, PaletteSeed};
use talia_native_parts::empty::{Empty, Tile};
use talia_native_parts::{Paint, values};

static SIGN: Icon = Icon {
    name: "empty-test",
    view: 16.0,
    body: r#"<path d="M2 2h12v12H2z"/>"#,
};
const TITLE: &str = "No lamps are lit in any of the lighthouses that were asked";
const WORDS: &str = "Light one, and it stands here with the others of the coast, the newest first. \
                     What was lit before is under another name.";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Notice,
    Page,
}

struct Shown {
    kit: Kit,
    kind: Kind,
}

fn view(shown: &Shown, _: &mut Cx<Shown>) -> El {
    let ink = Color::srgb_u8(20, 20, 20);
    let paint = Paint {
        kit: &shown.kit,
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
    };
    let empty = match shown.kind {
        Kind::Notice => Empty::notice(&SIGN, TITLE),
        Kind::Page => Empty::page(el().key("ghost").h(60.0), TITLE).tiles(
            "tiles",
            [
                Tile::new(&SIGN, "By hand", WORDS).build(paint).key("one"),
                Tile::new(&SIGN, "By itself", "At dusk.")
                    .action(el().key("foot").size(60.0, 24.0))
                    .build(paint)
                    .key("two"),
            ],
        ),
    };
    let buttons = ["light", "ask"].map(|key| el().key(key).size(120.0, 28.0));
    let empty = empty.words(WORDS).actions("buttons", buttons);
    col().w_full().child(empty.build(paint).key("empty"))
}

fn window(wide: f32, kind: Kind) -> Runtime<Shown> {
    let spec = AppSpec::new("empty", (wide, 900.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || Shown {
        kit: Kit::from_palette(PaletteSeed {
            bg: Color::WHITE,
            fg: Color::BLACK,
            accent: Color::BLACK,
        }),
        kind,
    });
    let mut runtime = host.headless_runtime((wide, 900.0), Env::new(false, 1.0));
    for _ in 0..90 {
        if !runtime.frame(1.0 / 60.0) && runtime.next_wake().is_none() {
            return runtime;
        }
    }
    panic!("it never comes to rest");
}

fn found(runtime: &Runtime<Shown>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key}"))
}

fn said(runtime: &Runtime<Shown>, words: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.text.as_deref() == Some(words))
        .unwrap_or_else(|| panic!("{words}"))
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

fn middle(rect: [f32; 4]) -> f32 {
    rect[0] + rect[2] / 2.0
}

#[test]
fn a_notice_stands_in_the_middle_with_room_around_it() {
    let runtime = window(900.0, Kind::Notice);
    let (title, words) = (said(&runtime, TITLE), said(&runtime, WORDS));
    near(found(&runtime, "empty").rect[3], values::EMPTY_HIGH);
    for one in [title.rect, words.rect, found(&runtime, "buttons").rect] {
        near(middle(one), 450.0);
    }
    near(words.rect[1] - foot(title.rect), values::EMPTY_UNDER);
    for one in [title.rect, words.rect] {
        assert!(one[2] <= values::EMPTY_WIDE + 0.51, "{} wide", one[2]);
    }
    let buttons = found(&runtime, "light").rect;
    near(buttons[1] - foot(words.rect), values::EMPTY_GAP);
    let style = title.text_style.expect("its style");
    near(style.size, values::TEXT_LABEL);
    near(style.weight, values::MEDIUM);
}

#[test]
fn a_page_has_its_ghost_over_its_words_and_equal_tiles_under_them() {
    let runtime = window(900.0, Kind::Page);
    let (ghost, title) = (found(&runtime, "ghost").rect, said(&runtime, TITLE));
    near(ghost[1], values::EMPTY_PAGE_OVER);
    near(ghost[2], values::EMPTY_PAGE_WIDE);
    near(title.rect[1] - foot(ghost), values::EMPTY_PAGE_GAP);
    let [one, two] = ["one", "two"].map(|key| found(&runtime, key).rect);
    near(one[1], two[1]);
    near(one[2], two[2]);
    near(one[3], two[3]);
    near(two[0] - right(one), values::EMPTY_TILE_APART);
    near(right(two) - one[0], values::EMPTY_PAGE_WIDE);
    // Under few words the button still stands at the foot.
    let button = found(&runtime, "foot").rect;
    near(foot(two) - foot(button), values::EMPTY_TILE_PAD + 1.0);
    let mut headings = runtime.elements().into_iter();
    let heading = headings.find(|one| one.role == "heading");
    assert_eq!(heading.expect("a heading").text.as_deref(), Some(TITLE));
}

#[test]
fn without_room_the_tiles_stand_one_below_the_other_and_nothing_is_cut() {
    for (wide, kind) in [(240.0, Kind::Notice), (300.0, Kind::Page)] {
        let runtime = window(wide, kind);
        for one in runtime.elements() {
            assert!(!one.text_cut, "{:?} is cut", one.text);
            assert!(
                one.rect[0] >= -0.51 && right(one.rect) <= wide + 0.51,
                "{:?} {:?} leaves the window",
                one.key,
                one.text
            );
        }
        if kind == Kind::Page {
            let [one, two] = ["one", "two"].map(|key| found(&runtime, key).rect);
            near(two[1] - foot(one), values::EMPTY_TILE_APART);
            near(one[2], two[2]);
        }
    }
}
