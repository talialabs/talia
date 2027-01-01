//! The boxes and the colours of a dialog to search in. What they are held against is measured on the
//! web app's own in a browser: `tests/web/command.json`, written by
//! `tools/parts-video/web-command.mjs`.

use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Key, KeyEvent, Runtime, TextEdit,
    col, el,
};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::Paint;
use talia_native_parts::command::{self, Command, Row};

static DOT: Icon = Icon {
    name: "test-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="4" fill="currentColor"/>"#,
};

fn web() -> Value {
    serde_json::from_str(include_str!("web/command.json")).expect("the measured dialog")
}

fn number(value: &Value) -> f32 {
    value.as_f64().unwrap_or_else(|| panic!("{value}")) as f32
}

fn color(value: &Value) -> Color {
    let [r, g, b] = [0, 1, 2].map(|at| value[at].as_u64().expect("a channel") as u8);
    Color::srgb_u8(r, g, b).alpha(number(&value[3]))
}

struct Page {
    kit: Kit,
    words: Color,
    ground: Color,
    muted: Color,
    line: Color,
    typed: TextEdit,
    open: bool,
    /// So many rows more than there is room for.
    many: usize,
    none: bool,
    tall: bool,
    /// So many rows, of which those in sight are made.
    lazy: usize,
    /// Which of them the keys went to.
    at: usize,
}

fn paint(page: &Page) -> Paint<'_> {
    Paint {
        kit: &page.kit,
        ground: page.ground,
        raised: page.ground,
        words: page.words,
        muted: page.muted,
        line: page.line,
        edge: page.line,
        hover: page.words.alpha(0.06),
        input: page.muted,
        red: page.muted,
        styled: false,
    }
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let around = col()
        .w_full()
        .h_full()
        .child(el().key("before").size(20.0, 20.0).focusable(true));
    if !page.open {
        return around;
    }
    let paint = paint(page);
    let field = command::field(paint, &page.typed, "Search it")
        .on_edit(|page: &mut Page| &mut page.typed)
        .active_descendant(Some("marked".to_owned()))
        .build(paint.kit)
        .key("field")
        .autofocus();
    let row = |words: &str| Row::new(words).icon(paint, &DOT);
    let rows = if page.none {
        vec![command::nothing(paint, "Nothing found.").key("none")]
    } else {
        let first = [
            command::heading(paint, "Rows", true).key("heading"),
            row("Send it").build(paint).key("rest"),
            row("Send it").marked(true).build(paint).key("marked"),
            row("Send it").under("Lighthouse").build(paint).key("under"),
            row("Send it").off(true).build(paint).key("off"),
        ];
        let more = (0..page.many).map(|at| row("More").build(paint).key(format!("more-{at}")));
        first.into_iter().chain(more).collect()
    };
    let list = if page.lazy > 0 {
        let row = |page: &Page, at: usize| {
            let row = Row::new(format!("Row {at}")).marked(at == page.at);
            row.build(self::paint(page))
                .position_in_set(at + 1, page.lazy)
        };
        let key = |_: &Page, at: usize| format!("row-{at}");
        command::rows("rows", "What was found", page.lazy, key, row)
    } else {
        command::list("rows", "What was found", rows)
    };
    let hints = [
        command::hint(paint, &["↑", "↓"], "Navigate").key("navigate"),
        command::hint(paint, &["Enter"], "Take it").key("take"),
    ];
    let card = Command::new(
        "ground",
        "card",
        "Find it",
        command::held(field, "rows"),
        list,
        |page: &mut Page| page.open = false,
    )
    .foot(command::foot(paint, hints, Some("4 found".to_owned())));
    let card = if page.tall { card.tall() } else { card };
    around.child(card.build(paint))
}

fn window(theme: &str, size: (f32, f32), change: fn(&mut Page)) -> Runtime<Page> {
    let paint = web()[theme]["paint"].clone();
    let dark = theme == "dark";
    let spec = AppSpec::new("command", size, || unreachable!(), view);
    let host = Host::new_with(spec, move || {
        let (ground, words) = (color(&paint["popover"]), color(&paint["foreground"]));
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: ground,
            fg: words,
            accent: words,
        });
        kit.dark = dark;
        let mut page = Page {
            kit,
            words,
            ground,
            muted: color(&paint["muted-foreground"]),
            line: color(&paint["line"]),
            typed: TextEdit::default(),
            open: true,
            many: 0,
            none: false,
            tall: false,
            lazy: 0,
            at: 0,
        };
        change(&mut page);
        page
    });
    let mut runtime = host.headless_runtime(size, Env::new(dark, 1.0));
    rest(&mut runtime);
    runtime
}

fn rest(runtime: &mut Runtime<Page>) {
    // The caret of the field blinks for as long as it is there.
    for _ in 0..30 {
        runtime.frame(1.0 / 60.0);
    }
}

fn found(runtime: &Runtime<Page>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key}"))
}

/// Where it is in the card.
fn inside(runtime: &Runtime<Page>, key: &str) -> [f32; 4] {
    let card = found(runtime, "card").rect;
    let [x, y, wide, high] = found(runtime, key).rect;
    [x - card[0], y - card[1], wide, high]
}

/// The words `said` in what has this key.
fn words(runtime: &Runtime<Page>, key: &str, said: &str) -> ElementInfo {
    let path = format!("{}/", found(runtime, key).path);
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.path.starts_with(&path) && one.text.as_deref() == Some(said))
        .unwrap_or_else(|| panic!("{said} in {key}"))
}

#[track_caller]
fn near(is: f32, should: f32, what: &str) {
    assert!(
        (is - should).abs() < 0.6,
        "{what}: {is} instead of {should}"
    );
}

#[track_caller]
fn box_is(is: [f32; 4], should: &Value, what: &str) {
    for (at, is) in is.into_iter().enumerate() {
        near(is, number(&should[at]), &format!("{what} [{at}]"));
    }
}

#[track_caller]
fn same(is: Color, should: &Value, what: &str) {
    let should = color(should);
    let apart = [is.r - should.r, is.g - should.g, is.b - should.b];
    let apart = apart.into_iter().map(f32::abs).fold(0.0, f32::max);
    assert!(
        (is.a - should.a).abs() < 0.01 && (should.a < 0.1 || apart < 0.04),
        "{what}: {is:?} instead of {should:?}"
    );
}

const USUAL: (f32, f32) = (1200.0, 800.0);

#[test]
fn the_card_the_field_the_rows_and_the_foot_are_where_the_web_app_has_them() {
    let web = web();
    let web = &web["usual"]["few"];
    let runtime = window("light", USUAL, |_| ());
    box_is(found(&runtime, "card").rect, &web["card"], "card");
    for (ours, theirs) in [("rest", "rest"), ("under", "under")] {
        box_is(inside(&runtime, ours), &web[theirs]["box"], ours);
        let said = words(&runtime, ours, "Send it");
        let card = found(&runtime, "card").rect;
        let should = &web[theirs]["words"];
        near(
            said.rect[0] - card[0],
            number(&should["box"][0]),
            "words, left",
        );
        let middle = said.rect[1] + said.rect[3] / 2.0 - card[1];
        let theirs = number(&should["box"][1]) + number(&should["box"][3]) / 2.0;
        near(middle, theirs, "the middle of the words");
    }
    let second = words(&runtime, "under", "Lighthouse");
    let card = found(&runtime, "card").rect;
    near(
        second.rect[0] - card[0],
        number(&web["second"]["box"][0]),
        "second",
    );
    near(
        second.rect[1] - card[1],
        number(&web["second"]["box"][1]),
        "second",
    );
    box_is(
        inside(&runtime, "heading"),
        &web["heading"]["all"],
        "heading",
    );
    box_is(inside(&runtime, "foot"), &web["foot"]["box"], "foot");
    let does = words(&runtime, "foot", "Navigate");
    let size = does.text_style.expect("how it is written").size;
    near(size, number(&web["foot"]["size"]), "the words of a key");
    let sign = inside(&runtime, "sign");
    near(sign[0], number(&web["field"]["sign"][0]), "sign, left");
    let typed = { runtime.elements().into_iter() }.find(|one| one.role == "combobox");
    let typed = typed.expect("the field").rect[0] - card[0];
    near(typed, number(&web["field"]["left"]), "typed");
}

#[test]
fn it_stands_where_the_web_apps_does_and_is_no_higher_and_its_rows_scroll() {
    let web = web();
    for (name, size) in [("usual", USUAL), ("low", (1200.0, 400.0))] {
        let runtime = window("light", size, |page| page.many = 60);
        let card = found(&runtime, "card");
        box_is(card.rect, &web[name]["many"]["card"], name);
        box_is(
            inside(&runtime, "foot"),
            &web[name]["many"]["foot"]["box"],
            name,
        );
        assert!(found(&runtime, "rows").scroll_axes[1]);
    }
    // In a narrow one it keeps from the sides as there, and stays over the lower edge.
    let runtime = window("light", (400.0, 700.0), |page| page.many = 60);
    let card = found(&runtime, "card").rect;
    near(card[0], number(&web["narrow"]["many"]["card"][0]), "left");
    near(card[2], number(&web["narrow"]["many"]["card"][2]), "wide");
    assert!(card[1] + card[3] <= 700.0 - 16.0, "{card:?}");
}

#[test]
fn the_colours_are_those_of_the_web_apps_in_light_and_dark() {
    let web = web();
    for theme in ["light", "dark"] {
        let runtime = window(theme, USUAL, |_| ());
        for row in ["rest", "marked"] {
            same(found(&runtime, row).fill, &web[theme][row]["fill"], row);
            let said = words(&runtime, row, "Send it")
                .text_color
                .expect("a colour");
            same(said, &web[theme][row]["words"], row);
        }
        same(
            found(&runtime, "foot").fill,
            &web[theme]["foot"]["fill"],
            "foot",
        );
        let under = words(&runtime, "under", "Lighthouse")
            .text_color
            .expect("a colour");
        same(under, &web[theme]["second"], "second");
        let off = found(&runtime, "off").opacity;
        near(
            off * 100.0,
            number(&web[theme]["off"]["seen"]) * 100.0,
            "off",
        );
    }
}

/// What lists nothing before something is typed does not jump when rows come.
#[test]
fn a_tall_one_is_as_high_with_rows_as_without() {
    let high = |change: fn(&mut Page)| {
        let runtime = window("light", USUAL, change);
        let foot = inside(&runtime, "foot");
        let card = found(&runtime, "card").rect;
        near(
            foot[1] + foot[3],
            card[3] - 1.0,
            "the foot is at the lower edge",
        );
        card[3]
    };
    let without = high(|page| (page.tall, page.none) = (true, true));
    let with = high(|page| page.tall = true);
    let many = high(|page| (page.tall, page.many) = (true, 60));
    assert_eq!([with, many], [without; 2]);
}

#[test]
fn it_has_the_keyboard_and_gives_it_back() {
    let mut runtime = window("light", USUAL, |page| page.open = false);
    runtime.key(KeyEvent::from(Key::Tab));
    rest(&mut runtime);
    assert!(found(&runtime, "before").focused);
    for press_beside in [false, true] {
        runtime.update(|page, _| page.open = true);
        rest(&mut runtime);
        for letter in "fog".chars() {
            runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
        }
        rest(&mut runtime);
        assert_eq!(runtime.state.typed.text, "fog");
        if press_beside {
            runtime.pointer_down(20.0, 700.0);
            runtime.pointer_up(20.0, 700.0);
        } else {
            runtime.key(KeyEvent::from(Key::Escape));
        }
        rest(&mut runtime);
        assert!(!runtime.state.open);
        assert!(found(&runtime, "before").focused);
        runtime.update(|page, _| page.typed = TextEdit::default());
    }
}

#[test]
fn a_screen_reader_hears_the_field_its_list_and_the_marked_row() {
    let runtime = window("light", USUAL, |_| ());
    let tree = runtime.accessibility_tree();
    let node = |key: &str| {
        let found = { tree.nodes.iter() }.find(|(_, node)| node.author_id() == Some(key));
        found.unwrap_or_else(|| panic!("{key}"))
    };
    let (marked, row) = node("marked");
    let named = { tree.nodes.iter() }.find_map(|(_, node)| node.active_descendant());
    assert_eq!(named, Some(*marked));
    assert_eq!(row.is_selected(), Some(true));
    assert_eq!(node("under").1.label(), Some("Send it, Lighthouse"));
    assert!(node("off").1.is_disabled());
    assert_eq!(found(&runtime, "card").role, "dialog");
    let held = { runtime.elements().into_iter() }.find(|one| one.focused);
    assert_eq!(held.expect("the field").role, "combobox");
}

#[test]
fn of_many_rows_those_near_are_made_and_the_keys_reach_every_one() {
    let mut runtime = window("light", USUAL, |page| page.lazy = 1000);
    let made = |runtime: &Runtime<Page>| {
        let all = runtime.elements().into_iter();
        all.filter(|one| one.role == "option").count()
    };
    assert!((10..120).contains(&made(&runtime)), "{}", made(&runtime));
    let first = found(&runtime, "row-0").rect;
    near(first[3], 32.0, "a row");
    for at in [999, 500, 0] {
        runtime.update(|page, tx| {
            page.at = at;
            tx.scroll_into_view_in("rows", format!("row-{at}"));
        });
        rest(&mut runtime);
        let (row, list) = (
            found(&runtime, &format!("row-{at}")).rect,
            found(&runtime, "rows").rect,
        );
        assert!(row[1] >= list[1] && row[1] + row[3] <= list[1] + list[3]);
        assert!(made(&runtime) < 200, "{}", made(&runtime));
    }
}
