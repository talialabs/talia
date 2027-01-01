//! A menu's and a select's boxes, colours and keys, on Rune's own clock. What they are held against
//! is measured on the web app's own in a browser: `tests/web/menus.json`, written by
//! `tools/parts-video/web-menus.mjs`.

use rune::{
    Align, App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Key, KeyEvent, Runtime,
    Side, Tx, col, el, row,
};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::menu::{self, Row};
use talia_native_parts::popover::{self, At};
use talia_native_parts::{Paint, select, values};

static DOT: Icon = Icon {
    name: "test-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="4" fill="currentColor"/>"#,
};

const SIZE: (f32, f32) = (500.0, 700.0);
const WHY: &str = "The server is away";
const MEANS: &str = "Opens a thread that knows which one you mean";
const LONG: &str = "A name that is far too long to stand whole in a menu of this width";
/// The rows the keys go to, from the first to the last.
const KEYS: [&str; 9] = [
    "plain",
    "icon",
    "keys",
    "detail",
    "destructive",
    "check",
    "check.not",
    "radio",
    "radio.not",
];

/// A colour that says something.
fn bug() -> Color {
    Color::srgb_u8(220, 30, 40)
}

/// What the browser said.
fn web() -> Value {
    serde_json::from_str(include_str!("web/menus.json")).expect("the measured menus")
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
    ground: Color,
    words: Color,
    muted: Color,
    line: Color,
    open: bool,
    /// More rows than the window has room for.
    many: bool,
    /// The most the menu takes of the window.
    high: f32,
    /// How far down what opens it stands.
    down: f32,
    /// The red row is given its icon before it is red.
    turned: bool,
    /// One of the choices is chosen.
    chosen: bool,
    /// The first and the last row are off.
    ends_off: bool,
    /// There are no rows but two that are off.
    all_off: bool,
    /// A menu of its own width with the rarer rows alone.
    rare: bool,
    /// The rows lie in the page, under what opened them.
    lies: bool,
    /// Rows that come and go, are switched off and are chosen while the menu is open: the key,
    /// whether it is off, whether it is chosen.
    news: Option<Vec<(&'static str, bool, bool)>>,
    /// Where a right press opened it.
    point: Option<[f32; 2]>,
    pressed: Vec<&'static str>,
    /// How many keys went on to what is behind the menu.
    behind: usize,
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
    let paint = paint(page);
    let opener = select::button(paint, "Send it", page.open, false)
        .key("opener")
        .label("What to do")
        .on_press(|page: &mut Page| page.open = !page.open);
    let below = el().key("below").size(20.0, 20.0);
    let around = col()
        .w_full()
        .h_full()
        .items_start()
        .on_key(|page: &mut Page, _: &KeyEvent, _: &mut Tx| {
            page.behind += 1;
            false
        })
        .child(el().h(page.down))
        .child(opener)
        .child(below);
    if !page.open {
        return around.child(popover::layer());
    }
    let press = |row: Row, key: &'static str| {
        let row = row.build(paint).key(key);
        row.on_press(move |page: &mut Page| page.pressed.push(key))
    };
    let choice = |words: &str, on| Row::choice(words, on);
    let mut rows = vec![
        menu::heading(paint, "Heading").key("heading"),
        press(Row::new("Send it"), "plain"),
        press(Row::new("Open it").icon(&DOT), "icon"),
        press(Row::new("Keep it").keys("K"), "keys"),
        press(Row::new("Snooze").detail("18:00"), "detail"),
        press(
            if page.turned {
                Row::new("Take away").icon(&DOT).destroys()
            } else {
                Row::new("Take away").destroys().icon(&DOT)
            },
            "destructive",
        ),
        Row::new("Not now")
            .icon(&DOT)
            .off(WHY)
            .build(paint)
            .key("off"),
        menu::separator(paint).key("separator"),
        press(Row::check("Wrap", true), "check"),
        press(Row::check("Fold", false), "check.not"),
        press(choice("Newest", page.chosen), "radio"),
        press(choice("Oldest", false), "radio.not"),
    ];
    let off = |words: &str, key: &'static str| Row::new(words).off(WHY).build(paint).key(key);
    if page.ends_off {
        rows.insert(1, off("First", "off.first"));
        rows.push(off("Last", "off.last"));
    }
    if page.rare {
        rows = vec![
            press(Row::new("Ask").icon(&DOT).second(MEANS), "second"),
            press(Row::new("Bug").icon_in(&DOT, bug()), "coloured"),
            press(Row::new("Harbour").before(el().size(20.0, 20.0)), "own"),
            press(Row::new(LONG), "long"),
            press(Row::new("New").detail(LONG).cut(), "end.cut"),
            press(Row::new(LONG).detail("18:00"), "end.whole"),
            off(LONG, "long.off"),
        ];
    }
    if let Some(news) = &page.news {
        let row = |&(key, off, chosen): &(&'static str, bool, bool)| match off {
            true => Row::new(key).off(WHY).build(paint).key(key),
            false => press(Row::choice(key, chosen), key),
        };
        rows = news.iter().map(row).collect();
        if page.lies {
            let list = menu::inside(rows).key("panel").label("What to do");
            return around.child(list.w(200.0)).child(popover::layer());
        }
    }
    if page.lies {
        // As the list of a branch's commits: a row with what leads elsewhere beside it.
        let beside = el().size(40.0, 28.0).focusable(true).role("menuitem");
        let boxed = press(choice("The lamp turns", page.chosen), "boxed").grow(1.0);
        rows = vec![
            menu::note(paint, LONG).key("note"),
            press(Row::new("Turns").leads(), "leads"),
            row().child(boxed).child(beside.key("beside")),
        ];
        let list = menu::inside(rows).key("panel").label("What to do");
        return around.child(list.w(200.0)).child(popover::layer());
    }
    if page.all_off {
        rows = vec![off("First", "off.first"), off("Last", "off.last")];
    }
    if page.many {
        rows.extend((0..40).map(|at| {
            let row = Row::new(format!("More {at}")).build(paint);
            row.key(format!("more-{at}"))
        }));
    }
    let under = At {
        anchor: "opener".into(),
        side: Side::Bottom,
        align: Align::Start,
    };
    let at = page.point.map_or(under, |[x, y]| At::point(x, y));
    let panel = menu::menu::<Page>(paint, at, page.high, rows)
        .key("panel")
        .label("What to do");
    let panel = if page.rare { panel.w(200.0) } else { panel };
    around
        .child(popover::layer())
        .child(popover::float("floated", [panel]))
}

fn window(theme: &str) -> Runtime<Page> {
    window_of(theme, SIZE)
}

fn window_of(theme: &str, size: (f32, f32)) -> Runtime<Page> {
    let paint = web()[theme]["paint"].clone();
    let dark = theme == "dark";
    let spec = AppSpec::new("menu", size, || unreachable!(), view);
    let host = Host::new_with(spec, move || {
        let (ground, words) = (color(&paint["popover"]), color(&paint["foreground"]));
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: ground,
            fg: words,
            accent: words,
        });
        kit.dark = dark;
        kit.c.danger.fg = color(&paint["destructive-foreground"]);
        Page {
            kit,
            ground,
            words,
            muted: color(&paint["muted-foreground"]),
            line: color(&paint["line"]),
            open: true,
            many: false,
            high: 640.0,
            down: 0.0,
            turned: false,
            chosen: true,
            ends_off: false,
            all_off: false,
            rare: false,
            lies: false,
            news: None,
            point: None,
            pressed: Vec::new(),
            behind: 0,
        }
    });
    let mut runtime = host.headless_runtime(size, Env::new(dark, 1.0));
    rest(&mut runtime);
    runtime
}

const FRAME: f64 = 1.0 / 60.0;

fn rest(runtime: &mut Runtime<Page>) {
    for _ in 0..90 {
        if !runtime.frame(FRAME) && runtime.next_wake().is_none() {
            return;
        }
    }
    panic!("it never comes to rest");
}

fn change(runtime: &mut Runtime<Page>, change: impl FnOnce(&mut Page)) {
    runtime.update(|page, _| change(page));
    rest(runtime);
}

fn stroke(runtime: &mut Runtime<Page>, key: Key) {
    runtime.key(KeyEvent::from(key));
    rest(runtime);
}

fn found(runtime: &Runtime<Page>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key) && !one.exiting)
        .unwrap_or_else(|| panic!("{key}"))
}

fn there(runtime: &Runtime<Page>, key: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| one.key.as_deref() == Some(key) && !one.exiting)
}

/// The keyed row that has the keyboard.
fn held(runtime: &Runtime<Page>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

/// What is drawn in the row: its texts, from left to right, and its signs.
fn inside(runtime: &Runtime<Page>, key: &str) -> (Vec<ElementInfo>, Vec<ElementInfo>) {
    let around = format!("{}/", found(runtime, key).path);
    let all = runtime.elements().into_iter();
    all.filter(|one| one.path.starts_with(&around))
        .filter(|one| one.text.is_some() || one.text_color.is_some())
        .partition(|one| one.text.is_some())
}

#[track_caller]
fn near(is: f32, should: &Value, what: &str) {
    let should = number(should);
    assert!(
        (is - should).abs() < 0.02,
        "{what}: {is} instead of {should}"
    );
}

/// The same colour, but for the rounding of its eight bits and of its share in hundredths.
#[track_caller]
fn same(is: Color, should: &Value, what: &str) {
    let should = color(should);
    let apart = [is.r - should.r, is.g - should.g, is.b - should.b];
    let apart = apart.into_iter().map(f32::abs).fold(0.0, f32::max);
    assert!(
        (is.a - should.a).abs() < 0.01 && (should.a == 0.0 || apart < 0.04),
        "{what}: {is:?} instead of {should:?}"
    );
}

#[test]
fn the_panel_and_its_rows_have_the_boxes_of_the_web_apps() {
    let runtime = window("light");
    let web = web();
    let boxes = &web["boxes"];
    let panel = found(&runtime, "panel");
    let (opener, first) = (found(&runtime, "opener"), found(&runtime, "heading"));
    near(panel.radius, &boxes["menu"]["corner"], "the panel");
    near(
        first.rect[0] - panel.rect[0],
        &boxes["menu"]["left"],
        "left",
    );
    near(first.rect[1] - panel.rect[1], &boxes["menu"]["top"], "top");
    let gap = panel.rect[1] - opener.rect[1] - opener.rect[3];
    near(gap, &boxes["menu"]["gap"], "the gap");
    assert!(panel.rect[2] >= number(&boxes["menu"]["wide"]));
    for key in ["heading"].into_iter().chain(KEYS) {
        // One that is not chosen has the box of the chosen one, and was not measured.
        let should = &boxes[if key == "radio.not" { "radio" } else { key }];
        let row = found(&runtime, key);
        let (words, signs) = inside(&runtime, key);
        let style = words[0].text_style.as_ref().expect("a style");
        near(row.rect[3], &should["high"], key);
        near(row.radius, &should["corner"], key);
        near(style.size, &should["words"], key);
        near(style.weight, &should["weight"], key);
        near(words[0].rect[0] - row.rect[0], &should["left"], key);
        assert_eq!(!signs.is_empty(), should["icon"].is_number(), "{key}");
        if let Some(sign) = signs.first() {
            near(sign.rect[2], &should["icon"], key);
            near(sign.rect[0] - row.rect[0], &should["mark"], key);
        }
        if let Some(end) = words.get(1) {
            let style = end.text_style.as_ref().expect("a style");
            near(style.size, &should["end"], key);
            near(style.weight, &should["endWeight"], key);
            let right = row.rect[0] + row.rect[2] - end.rect[0] - end.rect[2];
            near(right, &should["endRight"], key);
        }
    }
    let rule = found(&runtime, "separator");
    let (above, below) = (found(&runtime, "off"), found(&runtime, "check"));
    let should = &boxes["separator"];
    near(rule.rect[3], &should["high"], "the line");
    let over = rule.rect[1] - above.rect[1] - above.rect[3];
    near(over, &should["above"], "over the line");
    let under = below.rect[1] - rule.rect[1] - rule.rect[3];
    near(under, &should["below"], "under the line");
    near(rule.rect[0] - above.rect[0], &should["left"], "beside it");
}

#[test]
fn a_select_has_the_box_of_the_web_apps() {
    let runtime = window("light");
    let should = &web()["boxes"]["select.default"];
    let button = found(&runtime, "opener");
    let (words, signs) = inside(&runtime, "opener");
    near(button.rect[3], &should["high"], "high");
    near(button.radius, &should["corner"], "corner");
    near(words[0].rect[0] - button.rect[0], &should["left"], "words");
    let arrow = &signs[0].rect;
    near(arrow[2], &should["icon"], "arrow");
    let after = button.rect[0] + button.rect[2] - arrow[0] - arrow[2];
    near(after, &should["after"], "after the arrow");
}

#[test]
fn the_colours_are_those_of_the_web_apps_in_light_and_dark() {
    for theme in ["light", "dark"] {
        let mut runtime = window(theme);
        let web = web()[theme].clone();
        let fill = |runtime: &Runtime<Page>, key: &str| {
            let row = found(runtime, key);
            row.effective_fill.unwrap_or(Color::TRANSPARENT)
        };
        for key in KEYS {
            let what = format!("{theme}, {key}");
            let (words, signs) = inside(&runtime, key);
            same(fill(&runtime, key), &web[key]["fill"], &what);
            same(words[0].text_color.expect("ink"), &web[key]["words"], &what);
            if let Some(sign) = signs.first() {
                same(sign.text_color.expect("ink"), &web[key]["icon"], &what);
            }
        }
        // The pointer marks a row, and a chosen one more than another.
        for (key, should) in [("icon", "lit"), ("radio", "radio.lit")] {
            let [x, y, wide, high] = found(&runtime, key).rect;
            runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
            rest(&mut runtime);
            let what = format!("{theme}, {key} with the mark");
            same(fill(&runtime, key), &web[should]["fill"], &what);
        }
        let open = fill(&runtime, "opener");
        same(open, &web["select.open"]["fill"], "an open select");
        change(&mut runtime, |page| page.open = false);
        runtime.pointer_move(SIZE.0 - 1.0, SIZE.1 - 1.0);
        rest(&mut runtime);
        let shut = fill(&runtime, "opener");
        same(shut, &web["select.default"]["fill"], "a select");
    }
}

#[test]
fn the_keys_go_round_and_press() {
    let mut runtime = window("light");
    runtime.update(|_, tx| tx.focus("plain", true));
    rest(&mut runtime);
    // Also to what is off, so that why is heard; there they do nothing.
    let (above, below) = KEYS.split_at(5);
    for key in { above.iter() }.chain(&["off"]).chain(below) {
        assert_eq!(held(&runtime).as_deref(), Some(*key));
        if *key == "off" {
            let mark = found(&runtime, "off").effective_fill;
            assert!(mark.is_some_and(|mark| mark.a > 0.0), "{mark:?}");
            // One that no menu takes goes on, and these two do not.
            stroke(&mut runtime, Key::Function(5));
            let behind = runtime.state.behind;
            assert!(behind > 0);
            stroke(&mut runtime, Key::Enter);
            stroke(&mut runtime, Key::Text(" ".to_owned()));
            assert_eq!(runtime.state.behind, behind);
            assert_eq!(held(&runtime).as_deref(), Some("off"));
            assert!(runtime.state.pressed.is_empty());
        }
        stroke(&mut runtime, Key::Down);
    }
    assert_eq!(held(&runtime).as_deref(), Some("plain"));
    stroke(&mut runtime, Key::Down);
    assert_eq!(held(&runtime).as_deref(), Some("icon"));
    stroke(&mut runtime, Key::End);
    assert_eq!(held(&runtime).as_deref(), Some("radio.not"));
    stroke(&mut runtime, Key::Home);
    assert_eq!(held(&runtime).as_deref(), Some("plain"));
    stroke(&mut runtime, Key::Up);
    assert_eq!(held(&runtime).as_deref(), Some("radio.not"));
    stroke(&mut runtime, Key::Text("w".to_owned()));
    assert_eq!(held(&runtime).as_deref(), Some("check"));
    stroke(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.pressed, ["check"]);
    stroke(&mut runtime, Key::Text(" ".to_owned()));
    assert_eq!(runtime.state.pressed, ["check", "check"]);
}

#[test]
fn the_keys_begin_at_the_chosen_row_or_at_the_first_or_last_that_is_not_off() {
    for (chosen, down, up) in [(true, "radio", "radio"), (false, "plain", "radio.not")] {
        let mut runtime = window("light");
        change(&mut runtime, |page| {
            (page.chosen, page.ends_off) = (chosen, true);
        });
        runtime.update(|_, tx| tx.focus_next_in("panel", true));
        rest(&mut runtime);
        assert_eq!(held(&runtime).as_deref(), Some(down), "chosen: {chosen}");
        runtime.update(|_, tx| tx.focus_in("panel", menu::UP, true));
        rest(&mut runtime);
        assert_eq!(held(&runtime).as_deref(), Some(up), "chosen: {chosen}");
    }
}

#[test]
fn a_menu_whose_rows_are_all_off_is_gone_through_from_either_end() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.all_off = true);
    runtime.update(|_, tx| tx.focus_next_in("panel", true));
    rest(&mut runtime);
    assert_eq!(held(&runtime).as_deref(), Some("off.first"));
    runtime.update(|_, tx| tx.focus_in("panel", menu::UP, true));
    rest(&mut runtime);
    assert_eq!(held(&runtime).as_deref(), Some("off.last"));
}

#[test]
fn the_chosen_row_is_in_sight_as_the_menu_opens() {
    let mut runtime = window("light");
    change(&mut runtime, |page| (page.open, page.high) = (false, 120.0));
    runtime.update(|page, _| page.open = true);
    // From the first frame on, and without the keyboard.
    for _ in 0..3 {
        runtime.frame(FRAME);
        let [_, y, _, high] = found(&runtime, "panel").rect;
        let [_, top, _, tall] = found(&runtime, "radio").rect;
        assert!(top >= y && top + tall <= y + high, "{top} in {y}, {high}");
    }
    assert_eq!(held(&runtime), None);
}

#[test]
fn a_second_line_a_coloured_icon_and_a_picture_stand_in_a_row() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.rare = true);
    let row = found(&runtime, "second");
    let said = format!("Ask, {MEANS}");
    assert_eq!(row.label.as_deref(), Some(said.as_str()));
    let (words, signs) = inside(&runtime, "second");
    assert_eq!(words[1].text.as_deref(), Some(MEANS));
    // It takes the lines it needs, and the icon stays beside the first.
    assert!(words[1].rect[1] >= words[0].rect[1] + words[0].rect[3]);
    assert!(row.rect[3] >= words[0].rect[3] + words[1].rect[3]);
    let down = signs[0].rect[1] - row.rect[1];
    assert!((down - 6.0).abs() < 0.02, "{down}");

    let (_, signs) = inside(&runtime, "coloured");
    let ink = signs[0].text_color.expect("ink");
    let should = bug();
    let apart = [ink.r - should.r, ink.g - should.g, ink.b - should.b];
    assert!(apart.into_iter().all(|one| one.abs() < 0.01), "{ink:?}");

    let row = found(&runtime, "own");
    let (words, _) = inside(&runtime, "own");
    let left = words[0].rect[0] - row.rect[0];
    let should = values::MENU_ROW_PAD + 20.0 + values::MENU_GAP;
    assert!((left - should).abs() < 0.02, "{left}");
}

#[test]
fn words_that_are_cut_stand_whole_under_the_pointer() {
    let mut runtime = window("light");
    assert_eq!(found(&runtime, "plain").help, None);
    change(&mut runtime, |page| page.rare = true);
    assert_eq!(found(&runtime, "coloured").help, None);
    assert_eq!(found(&runtime, "long").help.as_deref(), Some(LONG));
    // With why it is off.
    let both = found(&runtime, "long.off").help.unwrap_or_default();
    assert!(both.contains(LONG) && both.contains(WHY), "{both}");
}

/// Either the words make room for what is at the end, or that for them.
#[test]
fn what_stands_at_the_end_is_cut_where_the_row_says_so() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.rare = true);
    let end = |one: &ElementInfo| one.rect[0] + one.rect[2];
    let of = |key: &str| {
        let row = found(&runtime, key);
        let (mut words, _) = inside(&runtime, key);
        words.sort_by(|one, other| one.rect[0].total_cmp(&other.rect[0]));
        let [words, detail] = &words[..] else {
            panic!("{key}: {words:?}");
        };
        assert!(
            end(words) <= detail.rect[0] + 0.5,
            "{key}: one is over the other"
        );
        assert!(end(detail) <= end(&row), "{key}: it hangs out of the row");
        [words.rect[2], detail.rect[2], row.rect[2]]
    };
    let [words, detail, row] = of("end.cut");
    assert!(words > 20.0 && words < 60.0, "\"New\" is {words} wide");
    assert!(detail > row / 2.0, "the rest is {detail} of {row}");
    let [words, detail, row] = of("end.whole");
    assert!(
        words > row / 2.0 && detail > 30.0,
        "{words} and {detail} of {row}"
    );
}

#[test]
fn a_right_press_has_its_menu_at_the_pointer_and_inside_the_window() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.point = Some([60.0, 90.0]));
    let [x, y, ..] = found(&runtime, "panel").rect;
    assert!((x - 60.0).abs() < 1.0 && (y - 90.0).abs() < 1.0, "{x}, {y}");
    let corner = [SIZE.0 - 10.0, SIZE.1 - 10.0];
    change(&mut runtime, |page| page.point = Some(corner));
    let [x, y, wide, high] = found(&runtime, "panel").rect;
    assert!(x >= 0.0 && x + wide <= SIZE.0, "{x}, {wide} wide");
    assert!(y >= 0.0 && y + high <= SIZE.1, "{y}, {high} high");
}

#[test]
fn a_row_says_all_that_is_seen_in_it() {
    let runtime = window("light");
    let said = |key: &str| found(&runtime, key).label;
    assert_eq!(said("plain").as_deref(), Some("Send it"));
    assert_eq!(said("keys").as_deref(), Some("Keep it, K"));
    assert_eq!(said("detail").as_deref(), Some("Snooze, 18:00"));
}

#[test]
fn what_takes_away_is_red_whatever_is_said_of_it_first() {
    let web = web();
    for theme in ["light", "dark"] {
        let mut runtime = window(theme);
        change(&mut runtime, |page| page.turned = true);
        let (words, signs) = inside(&runtime, "destructive");
        let should = &web[theme]["destructive"];
        same(words[0].text_color.expect("ink"), &should["words"], theme);
        same(signs[0].text_color.expect("ink"), &should["icon"], theme);
    }
}

#[test]
fn there_is_one_mark_for_the_pointer_and_the_keys() {
    let mut runtime = window("light");
    runtime.update(|_, tx| tx.focus("plain", true));
    rest(&mut runtime);
    let [x, y, wide, high] = found(&runtime, "keys").rect;
    runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
    rest(&mut runtime);
    assert_eq!(held(&runtime).as_deref(), Some("keys"));
    let marked = KEYS.into_iter().filter(|key| {
        let fill = found(&runtime, key).effective_fill;
        *key != "radio" && fill.is_some_and(|fill| fill.a > 0.0)
    });
    assert_eq!(marked.collect::<Vec<_>>(), ["keys"]);
}

#[test]
fn what_is_off_is_dimmed_says_why_and_takes_no_mark_of_the_pointer() {
    let mut runtime = window("light");
    let off = found(&runtime, "off");
    assert!(off.disabled);
    assert!((off.opacity - values::DIMMED).abs() < 0.01);
    let [x, y, wide, high] = off.rect;
    runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
    rest(&mut runtime);
    let fill = found(&runtime, "off").effective_fill;
    assert!(fill.is_none_or(|fill| fill.a == 0.0));
    assert_ne!(held(&runtime).as_deref(), Some("off"));
    // Its reason is heard, and seen once the pointer rests there.
    assert_eq!(off.help.as_deref(), Some(WHY));
    for _ in 0..120 {
        runtime.frame(FRAME);
    }
    let seen = runtime.help_tooltip().map(|(words, _)| words.to_owned());
    assert_eq!(seen.as_deref(), Some(WHY));
}

#[test]
fn it_is_there_at_once_and_gone_at_once_and_pushes_nothing() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.open = false);
    let below = found(&runtime, "below").rect;
    runtime.update(|page, _| page.open = true);
    runtime.frame(FRAME);
    let panel = found(&runtime, "panel");
    assert!((panel.opacity - 1.0).abs() < f32::EPSILON);
    assert_eq!(found(&runtime, "below").rect, below);
    rest(&mut runtime);
    assert_eq!(found(&runtime, "panel").rect, panel.rect);
    runtime.update(|page, _| page.open = false);
    runtime.frame(FRAME);
    assert!(!there(&runtime, "panel"));
    let all = runtime.elements();
    assert!(!all.iter().any(|one| one.key.as_deref() == Some("panel")));
}

#[test]
fn it_stays_inside_the_window_and_scrolls_there() {
    let mut runtime = window("light");
    for down in [0.0, 300.0, 640.0] {
        change(&mut runtime, |page| {
            (page.many, page.down) = (true, down);
        });
        let [x, y, wide, high] = found(&runtime, "panel").rect;
        assert!(x >= 0.0 && y >= 0.0, "{down}: {x} {y}");
        assert!(x + wide <= SIZE.0 && y + high <= SIZE.1, "{down}: {high}");
        // The last row is reached.
        runtime.update(|_, tx| tx.focus("plain", true));
        rest(&mut runtime);
        stroke(&mut runtime, Key::Up);
        let last = held(&runtime).expect("a row");
        let [_, top, _, tall] = found(&runtime, &last).rect;
        assert!(top >= y && top + tall <= y + high, "{down}: {last}");
    }
}

#[test]
fn it_is_no_higher_than_it_may_be_and_scrolls_there() {
    let mut runtime = window("light");
    let whole = found(&runtime, "panel").rect[3];
    assert!(whole < 640.0, "no higher than its rows: {whole}");
    change(&mut runtime, |page| page.high = 120.0);
    let [_, y, _, high] = found(&runtime, "panel").rect;
    assert!((high - 120.0).abs() < 0.02, "{high}");
    // Only a key scrolls: Rune's `Tx::focus` leaves the list where it is.
    runtime.update(|_, tx| tx.focus("plain", true));
    rest(&mut runtime);
    stroke(&mut runtime, Key::End);
    assert_eq!(held(&runtime).as_deref(), Some("radio.not"));
    let [_, top, _, tall] = found(&runtime, "radio.not").rect;
    assert!(
        top >= y && top + tall <= y + high,
        "{top} in {y} and {high}"
    );
}

#[test]
fn it_stays_inside_a_narrow_window() {
    const NARROW: f32 = 180.0;
    let runtime = window_of("light", (NARROW, SIZE.1));
    let [x, _, wide, _] = found(&runtime, "panel").rect;
    assert!(x >= 0.0 && x + wide <= NARROW, "{x}, {wide} wide");
    for key in KEYS {
        let [left, _, across, _] = found(&runtime, key).rect;
        assert!(left >= x && left + across <= x + wide, "{key}");
        for end in inside(&runtime, key).0 {
            let right = end.rect[0] + end.rect[2];
            assert!(right <= left + across, "{key}: {:?}", end.text);
        }
    }
}

#[test]
fn a_list_that_lies_in_a_card_has_the_keys_of_a_menu() {
    for (chosen, down) in [(true, "boxed"), (false, "leads")] {
        let mut runtime = window("light");
        change(&mut runtime, |page| {
            (page.chosen, page.lies) = (chosen, true);
        });
        let list = found(&runtime, "panel");
        assert_eq!(list.role, "menu");
        // It stands under what is there, and over nothing.
        let below = found(&runtime, "below").rect;
        assert!((list.rect[1] - below[1] - below[3]).abs() < 0.02);
        runtime.update(|_, tx| tx.focus_next_in("panel", true));
        rest(&mut runtime);
        assert_eq!(held(&runtime).as_deref(), Some(down), "chosen: {chosen}");
        runtime.update(|_, tx| tx.focus_in("panel", menu::UP, true));
        rest(&mut runtime);
        assert_eq!(held(&runtime).as_deref(), Some("boxed"));
        // What stands beside a row is reached too, and what only says something is not.
        for key in ["beside", "leads", "boxed"] {
            stroke(&mut runtime, Key::Down);
            assert_eq!(held(&runtime).as_deref(), Some(key));
        }
        stroke(&mut runtime, Key::Enter);
        assert_eq!(runtime.state.pressed, ["boxed"]);
    }
}

#[test]
fn a_line_that_only_says_something_wraps_and_a_row_that_leads_on_has_an_arrow() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.lies = true);
    let note = found(&runtime, "note");
    assert_eq!(note.accessible_name.as_deref(), Some(LONG));
    assert!(note.rect[3] > 1.5 * values::CONTROL_HIGH, "{:?}", note.rect);
    let leads = found(&runtime, "leads");
    assert_eq!(leads.accessible_name.as_deref(), Some("Turns"));
    let (_, signs) = inside(&runtime, "leads");
    let [arrow] = signs.as_slice() else {
        panic!("{signs:?}");
    };
    let end = leads.rect[0] + leads.rect[2] - values::MENU_ROW_PAD + values::MENU_LEADS_PULL;
    let at = arrow.rect[0] + arrow.rect[2];
    assert!((at - end).abs() < 0.02, "{at} instead of {end}");
}

type News = Vec<(&'static str, bool, bool)>;

/// The menu with `before`, the keyboard on `on`, and then `after` in its place.
fn after(lies: bool, before: News, on: &str, after: News) -> Runtime<Page> {
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        (page.lies, page.news) = (lies, Some(before));
    });
    runtime.update(|_, tx| tx.focus_in("panel", on, true));
    rest(&mut runtime);
    assert_eq!(held(&runtime).as_deref(), Some(on));
    change(&mut runtime, |page| page.news = Some(after));
    runtime
}

#[test]
fn the_keyboard_stays_on_its_row_while_the_others_change() {
    let (on, off, chosen) = (false, true, true);
    let cases: [(News, &str, News); 6] = [
        // The last one that can be used is another one.
        (
            vec![("a", on, false), ("b", off, false), ("c", off, false)],
            "a",
            vec![("a", on, false), ("b", on, false), ("c", on, false)],
        ),
        (
            vec![("a", on, false), ("b", on, false), ("c", on, false)],
            "c",
            vec![("a", on, false), ("b", on, false), ("c", off, false)],
        ),
        // There is only one, and more arrive around it.
        (
            vec![("b", on, false)],
            "b",
            vec![("a", on, false), ("b", on, false), ("c", on, false)],
        ),
        // Another one is chosen, then none, and the keyboard was on the chosen one.
        (
            vec![("a", on, chosen), ("b", on, false)],
            "a",
            vec![("a", on, false), ("b", on, chosen)],
        ),
        (
            vec![("a", on, chosen), ("b", on, false)],
            "a",
            vec![("a", on, false), ("b", on, false)],
        ),
        (
            vec![("a", on, false), ("b", on, false)],
            "a",
            vec![("a", on, chosen), ("b", on, false)],
        ),
    ];
    for lies in [false, true] {
        for (before, key, then) in cases.clone() {
            let case = format!("{key}, lies: {lies}: {before:?} and then {then:?}");
            let runtime = after(lies, before, key, then);
            assert_eq!(held(&runtime).as_deref(), Some(key), "{case}");
            assert!(found(&runtime, key).focus_visible, "{case}");
        }
    }
}

/// Never on the next one, which may do more: a Return that was on its way presses nothing.
#[test]
fn where_the_row_of_the_keyboard_goes_it_rests_on_none_and_the_arrows_begin_anew() {
    let row = |key, chosen| (key, false, chosen);
    let all = || vec![row("a", false), row("b", false), row("c", false)];
    let resting = |lies, before, on, after_it| {
        let mut runtime = after(lies, before, on, after_it);
        for key in ["a", "b", "c"] {
            assert_ne!(held(&runtime).as_deref(), Some(key), "lies: {lies}");
        }
        stroke(&mut runtime, Key::Enter);
        stroke(&mut runtime, Key::Text(" ".into()));
        assert!(runtime.state.pressed.is_empty(), "lies: {lies}");
        runtime
    };
    for lies in [false, true] {
        let two = || vec![row("a", false), row("c", false)];
        for (key, to) in [
            (Key::Down, "a"),
            (Key::Home, "a"),
            (Key::Up, "c"),
            (Key::End, "c"),
        ] {
            let mut runtime = resting(lies, all(), "b", two());
            stroke(&mut runtime, key);
            assert_eq!(held(&runtime).as_deref(), Some(to), "lies: {lies}");
            assert!(found(&runtime, to).focus_visible);
        }

        // The last one goes, and the only one before it may do more.
        let mut runtime = resting(lies, two(), "c", vec![row("a", false)]);
        stroke(&mut runtime, Key::Up);
        assert_eq!(held(&runtime).as_deref(), Some("a"), "lies: {lies}");

        // It begins at the chosen one, as when the menu opens.
        let mut runtime = resting(lies, all(), "a", vec![row("b", false), row("c", true)]);
        stroke(&mut runtime, Key::Down);
        assert_eq!(held(&runtime).as_deref(), Some("c"), "lies: {lies}");

        // Nothing is left, and then rows are there again.
        let mut runtime = resting(lies, all(), "b", Vec::new());
        change(&mut runtime, |page| page.news = Some(vec![row("a", false)]));
        stroke(&mut runtime, Key::Enter);
        assert!(runtime.state.pressed.is_empty());
        stroke(&mut runtime, Key::Down);
        assert_eq!(held(&runtime).as_deref(), Some("a"), "lies: {lies}");
    }
}

/// A screen reader never meets the two places that only hand the keyboard on, and it has words for
/// the one where the keyboard rests.
#[test]
fn a_screen_reader_meets_a_place_without_a_row_only_where_the_keyboard_can_rest() {
    let all = || vec![("a", false, false), ("b", false, false)];
    let says = |runtime: &Runtime<Page>, what: &str| {
        let tree = runtime.accessibility_tree();
        let met = |key| { tree.nodes.iter() }.any(|(_, node)| node.author_id() == Some(key));
        assert!(met("panel"), "{what}");
        for key in [menu::UP, menu::DOWN] {
            assert!(there(runtime, key) && !met(key), "{key}, {what}");
        }
        let on = { tree.nodes.iter() }.find(|(id, _)| *id == tree.focus);
        let (_, on) = on.unwrap_or_else(|| panic!("the keyboard is nowhere, {what}"));
        on.label().map(str::to_owned)
    };
    for lies in [false, true] {
        let runtime = after(lies, all(), "b", all());
        assert_eq!(says(&runtime, "on a row").as_deref(), Some("b"));

        let mut runtime = after(lies, all(), "b", vec![("a", false, false)]);
        assert_eq!(says(&runtime, "its row went").as_deref(), Some("Menu"));
        stroke(&mut runtime, Key::Down);
        assert_eq!(says(&runtime, "and on").as_deref(), Some("a"));

        // A list without rows, opened by either key.
        for place in [menu::UP, menu::DOWN] {
            let mut runtime = after(lies, all(), "b", all());
            runtime.update(move |page, tx| {
                page.news = Some(Vec::new());
                tx.focus_in("panel", place, true);
            });
            rest(&mut runtime);
            assert_eq!(says(&runtime, "no rows").as_deref(), Some("Menu"));
        }
    }
}

/// One goes that the keyboard has just left, or that led to another list in the same menu.
#[test]
fn the_keyboard_that_was_sent_elsewhere_stays_there_as_its_old_row_goes() {
    let row = |key, chosen| (key, false, chosen);
    let all = || vec![row("a", false), row("b", false), row("c", false)];
    for lies in [false, true] {
        let mut runtime = after(lies, all(), "b", all());
        stroke(&mut runtime, Key::Down);
        change(&mut runtime, |page| {
            page.news = Some(vec![row("a", false), row("c", false)]);
        });
        assert_eq!(held(&runtime).as_deref(), Some("c"), "lies: {lies}");

        for (chosen, to) in [(false, "d"), (true, "e")] {
            let mut runtime = after(lies, all(), "b", all());
            runtime.update(move |page, tx| {
                page.news = Some(vec![row("d", false), row("e", chosen)]);
                tx.focus_in("panel", menu::DOWN, true);
            });
            rest(&mut runtime);
            assert_eq!(held(&runtime).as_deref(), Some(to), "lies: {lies}");
        }
    }
}

#[test]
fn a_menu_that_closes_leaves_the_keyboard_where_it_was_sent() {
    let mut runtime = window("light");
    runtime.update(|_, tx| tx.focus("icon", true));
    rest(&mut runtime);
    runtime.update(|page, tx| {
        page.open = false;
        tx.focus("opener", true);
    });
    rest(&mut runtime);
    assert_eq!(held(&runtime).as_deref(), Some("opener"));
}
