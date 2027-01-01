//! The box, the colours and the keys of a list with a search field, on Rune's own clock. What they
//! are held against is measured on the web app's own in a browser: `tests/web/searched.json`,
//! written by `tools/parts-video/web-searched.mjs`.

use rune::a11y::Role;
use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Key, KeyEvent, Mods,
    PhysicalInput, PhysicalKeyCode, Runtime, col, el,
};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::menu::Row;
use talia_native_parts::searched::{Choice, Fits, Hears, Search, Searched};
use talia_native_parts::{Paint, popover, select};

static DOT: Icon = Icon {
    name: "test-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="4" fill="currentColor"/>"#,
};

const SIZE: (f32, f32) = (500.0, 700.0);

fn web() -> Value {
    serde_json::from_str(include_str!("web/searched.json")).expect("the measured list")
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
    open: bool,
    search: Search,
    chosen: &'static str,
    /// So many rows more than there is room for, the chosen one under them.
    many: usize,
    said: Option<&'static str>,
    /// Its [`Search`] says whether it is open, and the part makes its button.
    under: bool,
    off: bool,
    /// It is drawn in a box that the window lays out later, as the rows of a long list are.
    hidden: bool,
    taken: Vec<String>,
    /// What the list said of itself.
    lists: i32,
    by_word: bool,
    /// And all of them in the same of a row's words.
    apart: bool,
    /// Several rows can be on, and the list stays.
    several: bool,
    /// Those have a button, and there is a foot under them.
    buttons: bool,
    /// So many of these are gone, and the foot with the first.
    gone: usize,
    /// Its columns have names.
    columns: bool,
    /// What the place was asked for, as the list was typed in.
    asked: Vec<String>,
    /// The keyboard goes to another place than the button.
    elsewhere: bool,
    /// So far down stands the button.
    down: f32,
}

impl Hears for Page {
    fn list_is_open(&mut self, open: bool) {
        self.lists += if open { 1 } else { -1 };
    }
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

fn list(page: &Page) -> [El; 2] {
    let choice = |id: &str, words: &str| Choice::new(id, Row::choice(words, page.chosen == id));
    let mut choices = vec![
        choice("plain", "Harbour"),
        Choice::new(
            "icon",
            Row::choice("Lamp", page.chosen == "icon").icon(&DOT),
        ),
        choice("chosen", "Fog signal").also("horn"),
        Choice::new("off", Row::choice("Foghorn", false).off("It is away")),
        Choice::new("second", Row::choice("Tides", false).second("At the pier")),
        choice("last", "Fogbank"),
    ];
    if page.many > 0 {
        choices
            .extend((0..page.many).map(|at| choice(&format!("more-{at}"), &format!("Rope {at}"))));
        choices.push(Choice::new("deep", Row::choice("Anchor", true)));
    }
    if page.several {
        let check = |id: &'static str, words: &str| {
            let on = page.taken.iter().filter(|one| *one == id).count() % 2 == 1;
            Choice::new(id, Row::check(words, on))
        };
        choices = vec![
            check("all", "All signals").unsearched(),
            check("fog", "Fog signal"),
            check("lamp", "Lamp signal"),
        ];
    }
    if page.buttons {
        let button = |id: &str| {
            let pressed = format!("button {id}");
            let button = el().key(format!("{id}-button")).size(24.0, 24.0);
            button
                .focusable(true)
                .press_on_return()
                .preserve_focus_on_press(true)
                .on_press(move |page: &mut Page| page.taken.push(pressed.clone()))
        };
        let on = |id: &str| page.taken.iter().any(|one| one.ends_with(id));
        choices = { ["fog", "lamp"].iter() }
            .map(|id| {
                let row = Row::check(*id, on(id)).ticked().heard("on the pier");
                let row = row.end(el().key(format!("{id}-sign")).size(14.0, 14.0));
                Choice::new(*id, row.end_over(button(id))).begins(on(id))
            })
            .skip(page.gone)
            .collect();
        choices.extend((0..page.many).map(|at| choice(&format!("more-{at}"), "Rope")));
    }
    let list = Searched::new("list", "What to do", choices, |page: &mut Page| {
        &mut page.search
    })
    .hint("Search it")
    .named("What to look for")
    .wide(320.0)
    .on_close(|page: &mut Page, tx| {
        page.open = false;
        page.search = Search::default();
        tx.focus("opener", tx.by_keys());
    })
    .on_take(|page, id, _| page.taken.push(id.to_owned()))
    .on_typed(|page, _| page.asked.push(page.search.query().to_owned()));
    let list = if page.columns {
        list.columns("Signal", "Remote")
    } else {
        list
    };
    let list = if page.by_word {
        list.fits(Fits {
            words: str::to_lowercase,
            typed: |typed| {
                let typed = typed.to_lowercase();
                typed.split(' ').map(str::to_owned).collect()
            },
            apart: page.apart,
        })
    } else {
        list
    };
    let list = match page.said {
        Some(said) => list.said(said),
        None => list,
    };
    let list = if page.several { list.stays() } else { list };
    let list = if page.buttons {
        let foot = Row::check("Below the rows", true)
            .alone(paint(page), |page: &mut Page, _| {
                page.taken.push("foot".to_owned());
            })
            .key("foot-row");
        list.on_more(|page, id, _| page.taken.push(format!("more {id}")))
            .tab_inside()
            .foot((page.gone == 0).then_some(foot))
    } else {
        list
    };
    list.build(paint(page), &page.search, "opener")
}

/// A name that is in no words of its row.
fn meant(typed: &str) -> Option<&'static str> {
    (typed == "ha").then_some("Lamp")
}

/// Wider than the rows under it.
const BUTTON: f32 = 220.0;

fn under(page: &Page) -> El {
    let choices = ["Harbour", "Lamp"].map(|name| Choice::new(name, Row::choice(name, false)));
    let button = select::button(paint(page), "Harbour", page.search.is_open(), page.off);
    let list = Searched::new("own", "Where", choices.into(), |page: &mut Page| {
        &mut page.search
    })
    .off(page.off)
    .means(meant)
    .on_take(|page, id, _| page.taken.push(id.to_owned()));
    let list = if page.elsewhere {
        list.back_to(|_, tx| tx.focus("below", false))
    } else {
        list
    };
    let (button, list) = list.under(paint(page), &page.search, button.label("Where").w(BUTTON));
    let list = list.map(|list| popover::float("floated", list));
    col()
        .w_full()
        .h_full()
        .items_start()
        .child(button)
        .child(el().key("below").size(20.0, 20.0).focusable(true))
        .child(popover::layer())
        .children(list)
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    if page.under {
        return under(page);
    }
    let opener = select::button(paint(page), "Fog signal", page.open, false)
        .key("opener")
        .label("What to do")
        .on_press(|page: &mut Page| page.open = !page.open);
    let around = col()
        .w_full()
        .h_full()
        .items_start()
        .child(el().h(page.down))
        .child(opener)
        .child(el().key("below").size(20.0, 20.0).focusable(true))
        .child(popover::layer());
    if !page.open {
        return around;
    }
    let owner = popover::float("floated", list(page));
    if page.hidden {
        return around.child(col().key("row").child(owner));
    }
    around.child(owner)
}

fn window(theme: &str) -> Runtime<Page> {
    let paint = web()[theme]["paint"].clone();
    let dark = theme == "dark";
    let spec = AppSpec::new("searched", SIZE, || unreachable!(), view);
    let host = Host::new_with(spec, move || {
        let (ground, words) = (color(&paint["popover"]), color(&paint["foreground"]));
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: ground,
            fg: words,
            accent: words,
        });
        kit.dark = dark;
        Page {
            kit,
            words,
            ground,
            muted: color(&paint["muted-foreground"]),
            line: color(&paint["line"]),
            open: false,
            search: Search::default(),
            chosen: "chosen",
            many: 0,
            said: None,
            under: false,
            off: false,
            hidden: false,
            taken: Vec::new(),
            lists: 0,
            by_word: false,
            apart: false,
            several: false,
            buttons: false,
            gone: 0,
            columns: false,
            asked: Vec::new(),
            elsewhere: false,
            down: 0.0,
        }
    });
    let mut runtime = host.headless_runtime(SIZE, Env::new(dark, 1.0));
    rest(&mut runtime);
    runtime
}

fn opened(theme: &str) -> Runtime<Page> {
    let mut runtime = window(theme);
    runtime.click("opener");
    rest(&mut runtime);
    runtime
}

const FRAME: f64 = 1.0 / 60.0;

fn rest(runtime: &mut Runtime<Page>) {
    // The caret of the field blinks for as long as it is there.
    for _ in 0..30 {
        runtime.frame(FRAME);
    }
}

fn change(runtime: &mut Runtime<Page>, change: impl FnOnce(&mut Page)) {
    runtime.update(|page, _| change(page));
    rest(runtime);
}

fn stroke(runtime: &mut Runtime<Page>, key: Key) {
    runtime.key(KeyEvent::from(key));
    rest(runtime);
}

/// Without a drawing between the letters, as somebody who types fast.
fn types(runtime: &mut Runtime<Page>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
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

/// The ids of the rows, from the first to the last.
fn rows(runtime: &Runtime<Page>) -> Vec<String> {
    { runtime.elements().into_iter() }
        .filter(|one| one.role == "option" && !one.exiting)
        .filter_map(|one| Some(one.key?.strip_prefix("list-option-")?.to_owned()))
        .collect()
}

fn node<'a>(tree: &'a rune::a11y::TreeUpdate, key: &str) -> &'a rune::a11y::Node {
    let found = { tree.nodes.iter() }.find(|(_, node)| node.author_id() == Some(key));
    &found.unwrap_or_else(|| panic!("{key}")).1
}

/// The row that a screen reader is told of.
fn named(tree: &rune::a11y::TreeUpdate) -> Option<String> {
    let named = { tree.nodes.iter() }.find_map(|(_, node)| node.active_descendant())?;
    let row = { tree.nodes.iter() }.find(|(id, _)| *id == named);
    let key = row.and_then(|(_, node)| node.author_id()).expect("a row");
    Some(key["list-option-".len()..].to_owned())
}

/// The row with the mark, which the field names to a screen reader. It alone is drawn with it: the
/// chosen row at rest has a ground too, as dark as the mark of any other row.
#[track_caller]
fn marked(runtime: &Runtime<Page>) -> Option<String> {
    let tree = runtime.accessibility_tree();
    let own = named(&tree);
    let chosen = |id: &str| {
        let key = format!("list-option-{id}");
        let row = { tree.nodes.iter() }.find(|(_, node)| node.author_id() == Some(&*key));
        row.and_then(|(_, node)| node.is_selected()) == Some(true)
    };
    let [over, held] = paint(&runtime.state).grounds();
    for id in rows(runtime) {
        let should = match (own.as_ref() == Some(&id), chosen(&id)) {
            (true, true) => held.a,
            (true, false) | (false, true) => over.a,
            (false, false) => 0.0,
        };
        let is = found(runtime, &format!("list-option-{id}")).fill.a;
        assert!(
            (is - should).abs() < 0.005,
            "{id}: {is} instead of {should}"
        );
    }
    own
}

#[track_caller]
fn near(is: f32, should: &Value, what: &str) {
    let should = number(should);
    assert!(
        (is - should).abs() < 0.1,
        "{what}: {is} instead of {should}"
    );
}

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
fn the_panel_the_field_and_the_rows_have_the_boxes_of_the_web_apps() {
    let web = &web()["boxes"];
    let mut runtime = opened("light");
    let panel = found(&runtime, "list-content");
    near(panel.radius, &web["panel"]["corner"], "the panel's corner");
    let opener = found(&runtime, "opener").rect;
    let gap = panel.rect[1] - opener[1] - opener[3];
    near(gap, &web["panel"]["gap"], "the gap to the button");
    let (left, top) = (panel.rect[0], panel.rect[1]);

    let all = runtime.elements();
    let of = web["field"].clone();
    let input = { all.iter() }.find(|one| one.path.ends_with("list-search/value/input"));
    let input = input.expect("the field").rect;
    near(input[0] - left, &of["left"], "the field's words");
    let field = found(&runtime, "list-search").rect;
    near(field[1] - top, &of["top"], "the field");
    near(field[3], &of["high"], "the field's height");
    let first = found(&runtime, "list-option-plain").rect;
    near(first[1] - top, &of["list"], "the first row");
    near(first[0] - left, &of["listLeft"], "the first row's left");

    for (key, name) in [
        ("plain", "plain"),
        ("icon", "icon"),
        ("chosen", "chosen"),
        ("off", "off"),
    ] {
        let row = found(&runtime, &format!("list-option-{key}"));
        near(row.rect[3], &web[name]["high"], key);
        near(row.radius, &web[name]["corner"], key);
    }

    types(&mut runtime, "zz");
    rest(&mut runtime);
    let none = found(&runtime, "none").rect;
    near(
        none[3],
        &web["none"]["high"],
        "the words in place of the rows",
    );
    let high = found(&runtime, "list-content").rect[3];
    near(high, &web["none"]["all"], "the panel without rows");

    change(&mut runtime, |page| {
        page.search = Search::default();
        page.said = Some("Showing 6 of 9");
    });
    let said = found(&runtime, "said").rect;
    near(
        said[3],
        &web["status"]["high"],
        "what is said under the rows",
    );

    change(&mut runtime, |page| page.many = 40);
    let high = found(&runtime, "list-content").rect[3];
    near(high - 2.0, &web["panel"]["most"], "the most it is high");
}

#[test]
fn the_colours_are_those_of_the_web_apps_in_light_and_dark() {
    for theme in ["light", "dark"] {
        let web = &web()[theme];
        let mut runtime = opened(theme);
        let fill =
            |runtime: &Runtime<Page>, id: &str| found(runtime, &format!("list-option-{id}")).fill;
        same(
            fill(&runtime, "chosen"),
            &web["both"]["fill"],
            "marked and chosen",
        );
        same(fill(&runtime, "plain"), &web["plain"]["fill"], "at rest");
        stroke(&mut runtime, Key::Up);
        same(fill(&runtime, "icon"), &web["marked"]["fill"], "marked");
        same(fill(&runtime, "chosen"), &web["chosen"]["fill"], "chosen");
        let off = found(&runtime, "list-option-off").opacity;
        near(off, &web["off"]["seen"], "off");
    }
}

#[test]
fn the_field_has_the_keyboard_and_the_arrows_move_the_mark_round_past_what_is_off() {
    let mut runtime = opened("light");
    let held = |runtime: &Runtime<Page>| {
        let mut all = runtime.elements().into_iter();
        all.find(|one| one.focused).map(|one| one.path)
    };
    let field = held(&runtime).expect("the keyboard is somewhere");
    assert!(field.contains("/list-search/"), "{field}");
    assert_eq!(marked(&runtime).as_deref(), Some("chosen"));
    for (key, to) in [
        (Key::Down, "second"),
        (Key::Down, "last"),
        (Key::Down, "plain"),
        (Key::Up, "last"),
        (Key::Up, "second"),
        (Key::Up, "chosen"),
    ] {
        stroke(&mut runtime, key.clone());
        assert_eq!(marked(&runtime).as_deref(), Some(to), "{key:?}");
        assert_eq!(held(&runtime).as_deref(), Some(field.as_str()));
    }
    stroke(&mut runtime, Key::Down);
    stroke(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.taken, ["second"]);
    assert!(!runtime.state.open);
    assert!(found(&runtime, "opener").focus_visible);
}

#[test]
fn what_is_typed_leaves_what_fits_and_return_takes_the_first_even_before_it_is_drawn() {
    let mut runtime = opened("light");
    types(&mut runtime, "FOG");
    rest(&mut runtime);
    assert_eq!(rows(&runtime), ["chosen", "off", "last"]);
    assert_eq!(marked(&runtime).as_deref(), Some("chosen"));

    // By what stands under the words, and by words that are not seen.
    for (typed, id) in [("pier", "second"), ("horn", "chosen")] {
        let mut runtime = opened("light");
        types(&mut runtime, typed);
        runtime.key(KeyEvent::from(Key::Enter));
        rest(&mut runtime);
        assert_eq!(runtime.state.taken, [id], "{typed}");
    }

    // Nothing fits, or only what is off: nothing is taken and the list stays.
    for typed in ["zz", "foghorn"] {
        let mut runtime = opened("light");
        types(&mut runtime, typed);
        runtime.key(KeyEvent::from(Key::Enter));
        rest(&mut runtime);
        assert!(runtime.state.taken.is_empty(), "{typed}");
        assert!(runtime.state.open);
    }
}

#[test]
fn with_nothing_chosen_return_takes_nothing_and_the_arrows_begin_at_an_end() {
    for (key, to) in [(Key::Down, "plain"), (Key::Up, "last")] {
        let mut runtime = window("light");
        change(&mut runtime, |page| page.chosen = "");
        runtime.click("opener");
        rest(&mut runtime);
        assert_eq!(marked(&runtime), None);
        stroke(&mut runtime, Key::Enter);
        assert!(runtime.state.open && runtime.state.taken.is_empty());
        stroke(&mut runtime, key);
        assert_eq!(marked(&runtime).as_deref(), Some(to));
    }
}

#[test]
fn the_pointer_takes_the_mark_along_and_a_press_takes_the_row() {
    let mut runtime = opened("light");
    let [x, y, wide, high] = found(&runtime, "list-option-last").rect;
    runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
    rest(&mut runtime);
    assert_eq!(marked(&runtime).as_deref(), Some("last"));
    runtime.click("list-option-off");
    rest(&mut runtime);
    assert!(runtime.state.open && runtime.state.taken.is_empty());
    runtime.click("list-option-plain");
    rest(&mut runtime);
    assert_eq!(runtime.state.taken, ["plain"]);
    assert!(!runtime.state.open);
}

#[test]
fn escape_and_a_press_beside_it_close_it_and_what_was_typed_is_gone() {
    for beside in [false, true] {
        let mut runtime = opened("light");
        types(&mut runtime, "fog");
        rest(&mut runtime);
        if beside {
            runtime.click("list-scrim");
            rest(&mut runtime);
        } else {
            stroke(&mut runtime, Key::Escape);
        }
        assert!(!there(&runtime, "list-content"));
        assert!(found(&runtime, "opener").focused, "beside: {beside}");
        runtime.click("opener");
        rest(&mut runtime);
        assert_eq!(rows(&runtime).len(), 6);
    }
}

#[test]
fn the_chosen_row_is_in_sight_as_it_opens_and_what_is_marked_stays_so() {
    let mut runtime = window("light");
    change(&mut runtime, |page| (page.many, page.chosen) = (40, ""));
    runtime.click("opener");
    rest(&mut runtime);
    assert!(inside(&runtime, "deep"));
    stroke(&mut runtime, Key::Down);
    assert_eq!(marked(&runtime).as_deref(), Some("plain"));
    assert!(inside(&runtime, "plain"));

    // The chosen row goes with the second letter and comes back without it. The mark is at the first
    // row all the same, and Return takes one that is seen.
    types(&mut runtime, "ro");
    rest(&mut runtime);
    assert_eq!(marked(&runtime).as_deref(), Some("more-0"));
    stroke(&mut runtime, Key::Backspace);
    assert_eq!(marked(&runtime).as_deref(), Some("plain"));
    assert!(inside(&runtime, "plain"));
}

/// Whether a row is in sight.
fn inside(runtime: &Runtime<Page>, id: &str) -> bool {
    let list = found(runtime, "list-rows").rect;
    let row = found(runtime, &format!("list-option-{id}")).rect;
    row[1] >= list[1] && row[1] + row[3] <= list[1] + list[3]
}

#[test]
fn of_a_thousand_rows_those_near_are_made_and_the_keys_reach_every_one() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.many = 1000);
    change(&mut runtime, |page| page.chosen = "");
    runtime.click("opener");
    rest(&mut runtime);
    assert!(inside(&runtime, "deep"));
    for (key, to) in [
        (Key::Down, "plain"),
        (Key::Up, "deep"),
        (Key::Up, "more-999"),
    ] {
        stroke(&mut runtime, key);
        assert_eq!(marked(&runtime).as_deref(), Some(to));
        assert!(inside(&runtime, to), "{to}");
        let made = rows(&runtime).len();
        assert!(made < 100, "{made}");
    }
    let tree = runtime.accessibility_tree();
    let row = node(&tree, "list-option-more-999");
    // After the six over it, and with the chosen one under it.
    assert_eq!(row.position_in_set(), Some(1005));
    assert_eq!(node(&tree, "all").size_of_set(), Some(1007));
    stroke(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.taken, ["more-999"]);
}

/// As the web app's: on from the button, or back to it.
#[test]
fn tab_closes_it_and_goes_on_from_the_button() {
    for under in [false, true] {
        for (shift, to) in [(false, "below"), (true, "")] {
            let mut runtime = window("light");
            change(&mut runtime, |page| page.under = under);
            let (button, panel) = match under {
                true => ("own-trigger", "own-content"),
                false => ("opener", "list-content"),
            };
            runtime.click(button);
            rest(&mut runtime);
            types(&mut runtime, "l");
            let mods = Mods {
                shift,
                ..Mods::default()
            };
            runtime.key(KeyEvent {
                key: Key::Tab,
                mods,
            });
            rest(&mut runtime);
            assert!(!there(&runtime, panel), "{button}");
            let to = if to.is_empty() { button } else { to };
            assert!(found(&runtime, to).focus_visible, "{button}: {shift}");
            assert!(runtime.state.taken.is_empty());
            assert_eq!(runtime.state.lists, 0);
        }
    }
}

#[test]
fn escape_closes_it_also_where_nothing_has_the_keyboard() {
    let mut runtime = opened("light");
    runtime.update(|_, tx| tx.blur());
    rest(&mut runtime);
    assert!(there(&runtime, "list-content"));
    stroke(&mut runtime, Key::Escape);
    assert!(!there(&runtime, "list-content"));
}

/// A list may find in another way: here each word by itself.
#[test]
fn the_place_says_what_fits() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.by_word = true);
    runtime.click("opener");
    rest(&mut runtime);
    types(&mut runtime, "PIER tid");
    rest(&mut runtime);
    assert_eq!(rows(&runtime), ["second"]);
}

/// Its words, those under them and what else it is found by are then three texts, and not one.
#[test]
fn a_list_may_ask_each_of_the_words_of_a_row_by_itself() {
    let cases: [(&str, &[&str]); 6] = [
        ("PIER tid", &[]),
        ("pier the", &["second"]),
        ("tides", &["second"]),
        ("fog horn", &["off"]),
        ("signal horn", &[]),
        ("horn", &["chosen", "off"]),
    ];
    for (typed, fit) in cases {
        let mut runtime = window("light");
        change(&mut runtime, |page| {
            page.by_word = true;
            page.apart = true;
        });
        runtime.click("opener");
        rest(&mut runtime);
        types(&mut runtime, typed);
        rest(&mut runtime);
        assert_eq!(rows(&runtime), fit, "{typed}");
    }
}

/// Wherever it is drawn, with rows and without: the app counts it, and there is a list on the screen.
#[test]
fn a_list_of_which_several_can_be_on_stays_open_with_what_is_typed() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.several = true);
    runtime.click("opener");
    rest(&mut runtime);
    // None is chosen alone, so the mark waits for an arrow.
    assert_eq!(marked(&runtime), None);
    assert_eq!(rows(&runtime), ["all", "fog", "lamp"]);
    types(&mut runtime, "signal");
    rest(&mut runtime);
    // The row over them all is not one of what is looked for.
    assert_eq!(rows(&runtime), ["fog", "lamp"]);
    stroke(&mut runtime, Key::Enter);
    runtime.click("list-option-lamp");
    rest(&mut runtime);
    assert_eq!(runtime.state.taken, ["fog", "lamp"]);
    assert!(runtime.state.open);
    assert_eq!(rows(&runtime), ["fog", "lamp"]);
    let on = |runtime: &Runtime<Page>, id: &str| {
        let tree = runtime.accessibility_tree();
        node(&tree, &format!("list-option-{id}")).is_selected()
    };
    assert_eq!([on(&runtime, "fog"), on(&runtime, "lamp")], [Some(true); 2]);
    // The field still has the keyboard, and the mark is where the pointer was.
    stroke(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.taken, ["fog", "lamp", "lamp"]);
    assert_eq!(on(&runtime, "lamp"), Some(false));
    // One that is held down does not turn it on and off.
    let held = PhysicalInput::Key {
        key: PhysicalKeyCode::Enter,
        mods: Mods::default(),
        pressed: true,
        repeat: true,
        text: None,
        consumed_mods: Mods::default(),
    };
    runtime.physical_key_input(held, KeyEvent::from(Key::Enter), None);
    rest(&mut runtime);
    assert_eq!(runtime.state.taken.len(), 3);
    types(&mut runtime, "s");
    rest(&mut runtime);
    assert_eq!(runtime.state.search.query(), "signals");
    stroke(&mut runtime, Key::Escape);
    assert!(!runtime.state.open);
}

#[test]
fn what_is_typed_can_be_another_name_for_a_row_which_is_the_first_then() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.under = true);
    runtime.click("own-trigger");
    rest(&mut runtime);
    types(&mut runtime, "ha");
    rest(&mut runtime);
    let top = |key: &str| found(&runtime, key).rect[1];
    assert!(top("own-option-Lamp") < top("own-option-Harbour"));
    stroke(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.taken, ["Lamp"]);
}

#[test]
fn the_place_says_who_has_the_keyboard_after_it() {
    for (elsewhere, then) in [(false, "own-trigger"), (true, "below")] {
        for key in [Key::Enter, Key::Escape] {
            let mut runtime = window("light");
            change(&mut runtime, |page| {
                (page.under, page.elsewhere) = (true, elsewhere);
            });
            runtime.click("own-trigger");
            rest(&mut runtime);
            types(&mut runtime, "l");
            stroke(&mut runtime, key);
            assert!(!there(&runtime, "own-content"));
            assert!(found(&runtime, then).focused, "{then}");
        }
    }
}

#[test]
fn an_open_list_says_so_by_itself_and_a_closed_one_is_forgotten() {
    for hidden in [false, true] {
        let mut runtime = window("light");
        change(&mut runtime, |page| page.hidden = hidden);
        for _ in 0..2 {
            runtime.click("opener");
            rest(&mut runtime);
            assert_eq!(runtime.state.lists, 1);
            types(&mut runtime, "zz");
            rest(&mut runtime);
            assert!(rows(&runtime).is_empty());
            assert_eq!(runtime.state.lists, 1);
            assert_eq!(found(&runtime, "list-rows").role, "listbox");
            // No dialog: what opens over a list may open over this one.
            let all = runtime.elements();
            let dialog = all.iter().any(|one| one.role == "dialog");
            assert!(!dialog);
            stroke(&mut runtime, Key::Escape);
            assert_eq!(runtime.state.lists, 0);
            // The place goes with its list, and nobody closed it.
            runtime.click("opener");
            rest(&mut runtime);
            assert_eq!(runtime.state.lists, 1);
            change(&mut runtime, |page| page.open = false);
            assert_eq!(runtime.state.lists, 0);
        }
    }
}

#[test]
fn a_screen_reader_hears_the_field_the_rows_and_which_one_is_marked() {
    let mut runtime = opened("light");
    stroke(&mut runtime, Key::Down);
    let tree = runtime.accessibility_tree();
    let of = |key: &str| {
        let found = { tree.nodes.iter() }.find(|(_, node)| node.author_id() == Some(key));
        found.unwrap_or_else(|| panic!("{key}"))
    };
    let (list, rows) = of("list-rows");
    assert_eq!(rows.label(), Some("What to do"));
    let (row, node) = of("list-option-second");
    assert_eq!(node.label(), Some("Tides, At the pier"));
    // The fifth of six: AccessKit counts from 0, and the box of the rows has the number.
    assert_eq!(node.position_in_set(), Some(4));
    assert_eq!(of("all").1.size_of_set(), Some(6));
    assert_eq!(of("list-option-chosen").1.is_selected(), Some(true));
    let field = { tree.nodes.iter() }.find(|(_, node)| node.active_descendant() == Some(*row));
    let field = &field.expect("the field").1;
    assert_eq!(field.label(), Some("What to look for"));
    assert_eq!(field.role(), Role::EditableComboBox);
    assert_eq!(field.is_expanded(), Some(true));
    assert_eq!(field.controls(), [*list]);
}

/// What is said of the rows changes inside of something that stays, or it would not be read.
#[test]
fn a_screen_reader_hears_that_nothing_is_found_and_that_there_is_more() {
    let mut runtime = opened("light");
    let status = |runtime: &Runtime<Page>, key: &str| {
        let tree = runtime.accessibility_tree();
        let found = { tree.nodes.iter() }.find(|(_, node)| node.author_id() == Some(key));
        let (id, node) = found.unwrap_or_else(|| panic!("{key}"));
        assert_eq!(node.role(), Role::Status, "{key}");
        let words = { node.children().iter() }.filter_map(|child| {
            let child = { tree.nodes.iter() }.find(|(id, _)| id == child)?;
            child
                .1
                .value()
                .or_else(|| child.1.label())
                .map(str::to_owned)
        });
        (*id, words.collect::<String>())
    };
    let (none, said) = (status(&runtime, "none"), status(&runtime, "said"));
    assert_eq!((none.1.as_str(), said.1.as_str()), ("", ""));
    types(&mut runtime, "zz");
    change(&mut runtime, |page| page.said = Some("Showing 6 of 9"));
    assert_eq!(
        status(&runtime, "none"),
        (none.0, "No matches found.".to_owned())
    );
    assert_eq!(
        status(&runtime, "said"),
        (said.0, "Showing 6 of 9".to_owned())
    );
}

/// As the web app's: a shorter list does not go back to the side that it had no room on.
#[test]
fn it_stays_on_the_side_where_it_stands_until_it_is_closed() {
    let over = |runtime: &Runtime<Page>| {
        let [list, button] = ["list-content", "opener"].map(|key| found(runtime, key).rect);
        let over = list[1] + list[3] <= button[1];
        assert!(
            over || list[1] >= button[1] + button[3],
            "{list:?} {button:?}"
        );
        over
    };
    let mut runtime = window("light");
    // Room for the six rows under the button, and for a full list only above it.
    change(&mut runtime, |page| (page.down, page.many) = (390.0, 40));
    runtime.click("opener");
    rest(&mut runtime);
    assert!(over(&runtime));
    types(&mut runtime, "rope 12");
    rest(&mut runtime);
    assert_eq!(rows(&runtime), ["more-12"]);
    assert!(over(&runtime));
    stroke(&mut runtime, Key::Escape);
    // The next time it begins under the button again.
    change(&mut runtime, |page| page.many = 0);
    runtime.click("opener");
    rest(&mut runtime);
    assert!(!over(&runtime));
    // It goes to the other side when rows come that have no room, and not back without them.
    for many in [40, 0] {
        change(&mut runtime, |page| page.many = many);
        assert!(over(&runtime));
    }
}

/// A place whose [`Search`] says whether the list is open has nothing else to do for it.
#[test]
fn the_button_of_the_part_opens_it_closes_it_and_has_the_keyboard_after() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.under = true);
    let button = found(&runtime, "own-trigger");
    assert_eq!((button.role, button.expanded), ("combobox", Some(false)));
    runtime.click("own-trigger");
    rest(&mut runtime);
    assert_eq!(found(&runtime, "own-trigger").expanded, Some(true));
    // Nobody said how wide the list is: there is room to type all the same.
    assert_eq!(found(&runtime, "own-content").rect[2], BUTTON);
    // What is typed into is inside of the field.
    let held = { runtime.elements().into_iter() }.find(|one| one.focused);
    let held = held.expect("the keyboard is somewhere").path;
    assert!(held.contains("/own-search/"), "{held}");
    types(&mut runtime, "lam");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.taken, ["Lamp"]);
    assert!(!there(&runtime, "own-content"));
    assert!(found(&runtime, "own-trigger").focused);
    // An arrow opens it too, with nothing of what was typed, and Escape leaves all as it was.
    for key in [Key::Down, Key::Up, Key::Enter] {
        stroke(&mut runtime, key);
        assert!(there(&runtime, "own-option-Harbour"));
        stroke(&mut runtime, Key::Escape);
        assert!(!there(&runtime, "own-content"));
        assert!(found(&runtime, "own-trigger").focused);
    }
    assert_eq!(runtime.state.taken, ["Lamp"]);
    // What cannot be changed now cannot be opened, and is closed if it was open.
    runtime.click("own-trigger");
    rest(&mut runtime);
    change(&mut runtime, |page| page.off = true);
    assert!(!there(&runtime, "own-content"));
    assert_eq!(runtime.state.lists, 0);
}

fn with_buttons(many: usize) -> Runtime<Page> {
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        page.buttons = true;
        page.many = many;
    });
    runtime.click("opener");
    rest(&mut runtime);
    runtime
}

fn with_the_keyboard(runtime: &Runtime<Page>) -> String {
    let held = runtime.elements().into_iter().find(|one| one.focused);
    held.and_then(|one| one.key).unwrap_or_default()
}

fn shifted(runtime: &mut Runtime<Page>, key: Key) {
    let mods = Mods {
        shift: true,
        ..Mods::default()
    };
    runtime.key(KeyEvent { key, mods });
    rest(runtime);
}

#[test]
fn with_shift_a_row_joins_those_that_are_on_and_the_list_stays() {
    let mut runtime = with_buttons(0);
    // Nothing is marked yet, so nobody has chosen.
    shifted(&mut runtime, Key::Enter);
    assert!(runtime.state.taken.is_empty());
    stroke(&mut runtime, Key::Down);
    stroke(&mut runtime, Key::Down);
    shifted(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.taken, ["more lamp"]);
    assert!(there(&runtime, "list-content"));
    assert_eq!(
        named(&runtime.accessibility_tree()).as_deref(),
        Some("lamp")
    );
    stroke(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.taken, ["more lamp", "lamp"]);
    assert!(!there(&runtime, "list-content"));
    // It opens at the one that is on.
    runtime.click("opener");
    rest(&mut runtime);
    assert_eq!(
        named(&runtime.accessibility_tree()).as_deref(),
        Some("lamp")
    );
}

#[test]
fn tab_goes_through_the_buttons_and_the_foot_and_then_on_from_the_button_of_the_list() {
    let mut runtime = with_buttons(0);
    for next in ["fog-button", "lamp-button", "foot-row"] {
        stroke(&mut runtime, Key::Tab);
        assert_eq!(with_the_keyboard(&runtime), next);
    }
    shifted(&mut runtime, Key::Tab);
    assert_eq!(with_the_keyboard(&runtime), "lamp-button");
    stroke(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.taken, ["button lamp"]);
    assert!(there(&runtime, "list-content"));
    stroke(&mut runtime, Key::Tab);
    stroke(&mut runtime, Key::Tab);
    assert!(!there(&runtime, "list-content"));
    assert_eq!(with_the_keyboard(&runtime), "below");
    // Backwards out of the field it is the button.
    runtime.click("opener");
    rest(&mut runtime);
    shifted(&mut runtime, Key::Tab);
    assert!(!there(&runtime, "list-content"));
    assert_eq!(with_the_keyboard(&runtime), "opener");
}

/// As when a project is archived on another computer.
#[test]
fn where_the_last_button_goes_the_field_has_its_keyboard_and_the_list_stays() {
    let mut runtime = with_buttons(0);
    let field = with_the_keyboard(&runtime);
    stroke(&mut runtime, Key::Tab);
    stroke(&mut runtime, Key::Tab);
    assert_eq!(with_the_keyboard(&runtime), "lamp-button");
    change(&mut runtime, |page| page.gone = 1);
    assert_eq!(with_the_keyboard(&runtime), "lamp-button");
    change(&mut runtime, |page| page.gone = 2);
    rest(&mut runtime);
    assert!(there(&runtime, "list-content"));
    assert_eq!(with_the_keyboard(&runtime), field);
    // Tab itself goes on all the same.
    stroke(&mut runtime, Key::Tab);
    assert!(!there(&runtime, "list-content"));
    assert_eq!(with_the_keyboard(&runtime), "below");
}

/// A second press at the same place shall not meet the button beside.
#[test]
fn the_buttons_of_a_row_stay_where_they_are_as_it_gets_its_tick() {
    let mut runtime = with_buttons(0);
    let place = |runtime: &Runtime<Page>| found(runtime, "lamp-button").rect;
    let before = place(&runtime);
    change(&mut runtime, |page| page.taken.push("lamp".to_owned()));
    assert_eq!(place(&runtime), before);
}

#[test]
fn a_button_in_a_row_does_its_own_and_is_seen_on_the_marked_row() {
    let mut runtime = with_buttons(0);
    let field = with_the_keyboard(&runtime);
    let seen = |runtime: &Runtime<Page>, id: &str| found(runtime, &format!("{id}-button")).opacity;
    assert!(seen(&runtime, "fog") < 0.01 && seen(&runtime, "lamp") < 0.01);
    stroke(&mut runtime, Key::Down);
    assert!(seen(&runtime, "fog") > 0.99 && seen(&runtime, "lamp") < 0.01);
    runtime.click("lamp-button");
    rest(&mut runtime);
    assert_eq!(runtime.state.taken, ["button lamp"]);
    assert!(there(&runtime, "list-content"));
    let tree = runtime.accessibility_tree();
    let foot = { tree.nodes.iter() }.find(|(_, node)| node.author_id() == Some("foot-row"));
    assert_eq!(foot.expect("the foot").1.role(), Role::CheckBox);
    runtime.click("foot-row");
    rest(&mut runtime);
    assert_eq!(runtime.state.taken, ["button lamp", "foot"]);
    assert_eq!(with_the_keyboard(&runtime), field);
    let row = found(&runtime, "list-option-lamp");
    assert_eq!(row.label.as_deref(), Some("lamp, on the pier"));
    runtime.click("list-option-lamp");
    rest(&mut runtime);
    assert_eq!(runtime.state.taken.last().map(String::as_str), Some("lamp"));
}

#[test]
fn the_foot_stays_under_the_rows_however_many_there_are() {
    let few = with_buttons(0);
    let many = with_buttons(100);
    let [rows, foot, panel] = ["list-rows", "list-foot", "list-content"].map(|key| {
        let one = found(&many, key).rect;
        (one, found(&few, key).rect)
    });
    for ((rows, foot), panel) in [(rows.0, foot.0), (rows.1, foot.1)]
        .into_iter()
        .zip([panel.0, panel.1])
    {
        assert!(rows[1] + rows[3] <= foot[1] + 0.5, "{rows:?} {foot:?}");
        assert!(
            foot[1] + foot[3] <= panel[1] + panel[3],
            "{foot:?} {panel:?}"
        );
        assert!(panel[1] + panel[3] <= SIZE.1);
    }
    assert!((foot.0[3] - foot.1[3]).abs() < 0.5);
}

/// A place that asks somebody for the rows hears each letter, and has what is typed by then.
#[test]
fn the_place_hears_what_is_typed() {
    let mut runtime = opened("light");
    assert!(runtime.state.asked.is_empty());
    types(&mut runtime, "fo");
    rest(&mut runtime);
    assert_eq!(runtime.state.asked.last().map(String::as_str), Some("fo"));
    // The arrows and a closed list are not typing.
    let heard = runtime.state.asked.len();
    stroke(&mut runtime, Key::Down);
    stroke(&mut runtime, Key::Escape);
    assert_eq!(runtime.state.asked.len(), heard);
}

#[test]
fn the_names_of_the_columns_stand_over_the_words_and_the_end_of_the_rows() {
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        (page.several, page.columns) = (true, true)
    });
    runtime.click("opener");
    rest(&mut runtime);
    let place = |words: &str| {
        let mut all = runtime.elements().into_iter();
        let one = all.find(|one| one.text.as_deref() == Some(words));
        one.unwrap_or_else(|| panic!("no {words}")).rect
    };
    // Not the first row, whose words the button has too.
    let (name, end, row) = (place("Signal"), place("Remote"), place("Lamp signal"));
    assert!((name[0] - row[0]).abs() < 0.5, "{name:?} over {row:?}");
    let line = found(&runtime, "list-option-lamp").rect;
    let right = line[0] + line[2] - 8.0;
    assert!(
        (end[0] + end[2] - right).abs() < 0.5,
        "{end:?} over {line:?}"
    );
    assert!(name[1] + name[3] <= found(&runtime, "list-rows").rect[1] + 0.5);
}
