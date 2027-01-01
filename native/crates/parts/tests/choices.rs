//! One of a few, several of a few, and cards: their sizes, colours, keys, and what they do without
//! room. What they are held against is measured on the web app's own toggle group and card in a
//! browser: `tests/web/choices.json`, written by `tools/parts-video/web-choices.mjs`.

use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Key, KeyEvent, PaintCommand,
    Runtime, col,
};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::choice_card::{ChoiceCard, one_of};
use talia_native_parts::choices::{Chips, Choice, Segmented};
use talia_native_parts::{Paint, values};

/// What the browser said.
fn web() -> Value {
    serde_json::from_str(include_str!("web/choices.json")).expect("the measured choices")
}

fn number(value: &Value) -> f32 {
    value.as_f64().unwrap_or_else(|| panic!("{value}")) as f32
}

fn color(value: &Value) -> Color {
    let [r, g, b] = [0, 1, 2].map(|at| value[at].as_u64().expect("a channel") as u8);
    Color::srgb_u8(r, g, b).alpha(number(&value[3]))
}

static DASH: Icon = Icon {
    name: "dash",
    view: 24.0,
    body: r#"<path d="M5 12h14"/>"#,
};

const WHY: &str = "Not on this machine";

/// Three segments, three chips and three cards, one under the other.
struct Page {
    kit: Kit,
    ground: Color,
    words: Color,
    muted: Color,
    input: Color,
    says: [&'static str; 3],
    room: f32,
    fill: bool,
    /// Which one is on, of the segments and of the cards.
    on: Option<usize>,
    card: Option<usize>,
    chips: [bool; 3],
    /// The one in the middle is switched off, with a reason.
    unavailable: bool,
    /// All of the segments are.
    disabled: bool,
    /// The arrows choose, or only go: the other way round than each does by itself.
    turned: bool,
    /// The segments are signs.
    signs: bool,
    snug: bool,
    /// What the segments are called where their words say too little.
    called: Option<[&'static str; 3]>,
}

fn paint(page: &Page) -> Paint<'_> {
    Paint {
        kit: &page.kit,
        ground: page.ground,
        raised: page.ground,
        words: page.words,
        muted: page.muted,
        line: page.muted,
        edge: page.muted,
        hover: page.words.alpha(0.06),
        input: page.input,
        red: page.words,
        styled: false,
    }
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let paint = paint(page);
    let one = |of: &str, at: usize, on: bool| {
        let one = Choice::new(format!("{of}-{at}"), page.says[at], on);
        if page.unavailable && at == 1 {
            one.unavailable(WHY)
        } else {
            one
        }
    };
    let mut segments = Segmented::new("segments", "How to show it")
        .disabled(page.disabled)
        .choices([0, 1, 2].map(|at| {
            let mut one = one("segment", at, page.on == Some(at));
            if page.signs {
                one = one.sign(&DASH);
            }
            if let Some(names) = page.called {
                one = one.label(names[at]);
            }
            one.on_press(move |page: &mut Page| page.on = Some(at))
        }));
    if page.fill {
        segments = segments.fill();
    }
    if page.snug {
        segments = segments.snug();
    }
    if page.turned {
        segments = segments.arrows_choose();
    }
    let chips = Chips::new("chips", "Days").choices([0, 1, 2].map(|at| {
        one("chip", at, page.chips[at]).on_press(move |page: &mut Page| {
            page.chips[at] = !page.chips[at];
        })
    }));
    let cards = [0, 1, 2].map(|at| {
        ChoiceCard::new(page.says[at], page.card == Some(at))
            .about("What it does")
            .unavailable(page.unavailable && at == 1)
            .on_press(move |page: &mut Page| page.card = Some(at))
            .build(paint)
            .key(format!("card-{at}"))
    });
    let mut cards = one_of("Kind", col().key("cards").w_full().gap(8.0).children(cards));
    if page.turned {
        cards = cards.no_focus_follows();
    }
    let narrow = col()
        .w(page.room)
        .gap(8.0)
        .items_start()
        .child(segments.build(paint))
        .child(chips.build(paint))
        .child(cards);
    col().w_full().h_full().items_start().child(narrow)
}

fn window(theme: &str) -> Runtime<Page> {
    let ink = web()[theme]["paint"].clone();
    let dark = theme == "dark";
    let spec = AppSpec::new("choices", (500.0, 900.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || {
        let [ground, words, muted, input] =
            ["background", "foreground", "muted-foreground", "input"].map(|name| color(&ink[name]));
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: ground,
            fg: words,
            accent: words,
        });
        kit.dark = dark;
        Page {
            kit,
            ground,
            words,
            muted,
            input,
            says: ["Tokens", "Cost", "Sessions"],
            room: 400.0,
            fill: false,
            on: Some(0),
            card: Some(0),
            chips: [true, false, false],
            unavailable: false,
            disabled: false,
            turned: false,
            signs: false,
            snug: false,
            called: None,
        }
    });
    let mut runtime = host.headless_runtime((500.0, 900.0), Env::new(dark, 1.0));
    rest(&mut runtime);
    runtime
}

const FRAME: f64 = 1.0 / 60.0;

fn rest(runtime: &mut Runtime<Page>) {
    for _ in 0..90 {
        if !runtime.frame(FRAME) && runtime.next_wake().is_none() {
            assert!(!runtime.animating());
            return;
        }
    }
    panic!("it never comes to rest");
}

fn change(runtime: &mut Runtime<Page>, change: impl FnOnce(&mut Page)) {
    runtime.update(|page, _| change(page));
    rest(runtime);
}

fn press(runtime: &mut Runtime<Page>, key: Key) {
    runtime.key(KeyEvent::from(key));
    rest(runtime);
}

fn found(runtime: &Runtime<Page>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key}"))
}

/// What is inside the element of that key.
fn inside(runtime: &Runtime<Page>, key: &str) -> Vec<ElementInfo> {
    let all = runtime.elements();
    let around = all.iter().position(|one| one.key.as_deref() == Some(key));
    let within = |one: &&ElementInfo| {
        let mut above = one.parent;
        while above.is_some() && above != around {
            above = above.and_then(|at| all[at].parent);
        }
        above.is_some()
    };
    all.iter().filter(within).cloned().collect()
}

fn words_of(runtime: &Runtime<Page>, key: &str) -> ElementInfo {
    let mut all = inside(runtime, key).into_iter();
    all.find(|one| one.text.is_some()).expect("its words")
}

/// The key of what the keyboard is on.
fn at(runtime: &Runtime<Page>) -> Option<String> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.focused).and_then(|one| one.key)
}

#[track_caller]
fn near(is: f32, should: &Value, what: &str) {
    let should = number(should);
    assert!(
        (is - should).abs() < 0.02,
        "{what}: {is} instead of {should}"
    );
}

fn right(rect: [f32; 4]) -> f32 {
    rect[0] + rect[2]
}

fn foot(rect: [f32; 4]) -> f32 {
    rect[1] + rect[3]
}

#[test]
fn they_have_the_boxes_of_the_web_apps() {
    let runtime = window("light");
    let boxes = &web()["boxes"];
    for (around, one, called) in [
        ("segments", "segment", "segmented"),
        ("chips", "chip", "chips"),
    ] {
        let should = &boxes[called];
        let track = found(&runtime, around);
        let first = found(&runtime, &format!("{one}-0"));
        let second = found(&runtime, &format!("{one}-1"));
        let words = words_of(&runtime, &format!("{one}-0"));
        near(track.rect[3], &should["high"], called);
        near(track.radius, &should["track"], called);
        near(first.rect[0] - track.rect[0], &should["edge"], called);
        near(
            second.rect[0] - right(first.rect),
            &should["between"],
            called,
        );
        near(first.rect[3], &should["one"], called);
        near(first.radius, &should["corner"], called);
        near(words.rect[0] - first.rect[0], &should["left"], called);
        let style = words.text_style.as_ref().expect("their style");
        near(style.weight, &should["weight"], called);
        // As a button's beside it, and the web app's own wider one.
        near(style.size, &boxes["wide"]["words"], called);
    }
    let should = &boxes["card"];
    let card = found(&runtime, "card-0");
    let parts = inside(&runtime, "card-0");
    let name = words_of(&runtime, "card-0");
    let tick = { parts.iter() }
        .rfind(|one| one.text.is_none() && one.text_color.is_some())
        .expect("its tick");
    near(card.radius, &should["corner"], "card");
    near(name.rect[0] - card.rect[0], &should["left"], "card");
    near(tick.rect[2], &should["tick"], "card");
    near(
        right(card.rect) - right(tick.rect),
        &should["right"],
        "card",
    );
    let style = name.text_style.as_ref().expect("its style");
    near(style.size, &should["words"], "card");
    near(style.weight, &should["weight"], "card");
    assert!(card.rect[3] >= number(&should["high"]));
    // The tick is at the height of the name, not of the whole card.
    let middle = |rect: [f32; 4]| rect[1] + rect[3] / 2.0;
    assert!((middle(tick.rect) - middle(name.rect)).abs() < 0.51);
}

/// The same colour to the eye: over this ground, within a step or two of a screen's eight bits.
#[track_caller]
fn alike(is: Color, should: Color, ground: Color, what: &str) {
    let seen = |one: Color| {
        [(one.r, ground.r), (one.g, ground.g), (one.b, ground.b)].map(|(top, under)| {
            let [top, under] = [top, under].map(rune::theme::srgb_encode);
            top * one.a + under * (1.0 - one.a)
        })
    };
    for (is, should) in seen(is).into_iter().zip(seen(should)) {
        assert!((is - should).abs() < 0.008, "{what}: {is} for {should}");
    }
}

fn ground_of(runtime: &Runtime<Page>, key: &str) -> Color {
    let fill = found(runtime, key).effective_fill;
    fill.unwrap_or(Color::TRANSPARENT)
}

fn middle(runtime: &Runtime<Page>, key: &str) -> (f32, f32) {
    let [x, y, wide, high] = found(runtime, key).rect;
    (x + wide / 2.0, y + high / 2.0)
}

#[test]
fn a_segment_has_the_colours_of_the_web_apps() {
    let web = web();
    for theme in ["light", "dark"] {
        let mut runtime = window(theme);
        let ground = runtime.state.ground;
        let should = &web[theme];
        let track = ground_of(&runtime, "segments");
        alike(track, color(&should["track"]["fill"]), ground, theme);
        for (key, still, pointed) in [
            ("segment-1", "rest", "pointer"),
            ("segment-0", "chosen", "chosen-pointer"),
        ] {
            for look in [still, pointed] {
                if look == pointed {
                    let (x, y) = middle(&runtime, key);
                    runtime.pointer_move(x, y);
                    rest(&mut runtime);
                }
                let what = format!("{theme}, {look}");
                let should = &should[look];
                alike(
                    ground_of(&runtime, key),
                    color(&should["fill"]),
                    ground,
                    &what,
                );
                let ink = words_of(&runtime, key).text_color.expect("a colour");
                alike(ink, color(&should["words"]), ground, &what);
            }
        }
    }
}

#[test]
fn tab_comes_in_once_and_the_arrows_go_from_one_to_the_next() {
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        (page.on, page.card) = (Some(1), Some(2))
    });
    let mut stops = Vec::new();
    for _ in 0..3 {
        press(&mut runtime, Key::Tab);
        stops.push(at(&runtime).expect("a stop"));
    }
    assert_eq!(stops, ["segment-1", "chip-0", "card-2"]);

    let mut runtime = window("light");
    press(&mut runtime, Key::Tab);
    for (key, now) in [
        (Key::Right, 1),
        (Key::Right, 2),
        (Key::Left, 1),
        (Key::End, 2),
        (Key::Home, 0),
    ] {
        press(&mut runtime, key.clone());
        assert_eq!(at(&runtime), Some(format!("segment-{now}")), "{key:?}");
        // They only go: Space and Enter choose.
        assert_eq!(runtime.state.on, Some(0), "{key:?}");
    }
    for (key, now) in [(Key::Text(" ".into()), 1), (Key::Enter, 2)] {
        press(&mut runtime, Key::Right);
        press(&mut runtime, key.clone());
        assert_eq!(runtime.state.on, Some(now), "{key:?}");
    }

    // Of several too, and Space and Enter turn one on and off.
    press(&mut runtime, Key::Tab);
    press(&mut runtime, Key::Right);
    assert_eq!(at(&runtime).as_deref(), Some("chip-1"));
    assert_eq!(runtime.state.chips, [true, false, false]);
    press(&mut runtime, Key::Text(" ".into()));
    assert_eq!(runtime.state.chips, [true, true, false]);
    press(&mut runtime, Key::Text(" ".into()));
    assert_eq!(runtime.state.chips, [true, false, false]);

    press(&mut runtime, Key::Tab);
    press(&mut runtime, Key::Down);
    assert_eq!(at(&runtime).as_deref(), Some("card-1"));
    assert_eq!(runtime.state.card, Some(1), "cards are radios");
}

#[test]
fn a_place_says_whether_the_arrows_choose() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.turned = true);
    press(&mut runtime, Key::Tab);
    for (key, now) in [(Key::Right, 1), (Key::End, 2), (Key::Home, 0)] {
        press(&mut runtime, key.clone());
        assert_eq!(at(&runtime), Some(format!("segment-{now}")), "{key:?}");
        assert_eq!(runtime.state.on, Some(now), "{key:?}");
    }
    press(&mut runtime, Key::Tab);
    press(&mut runtime, Key::Tab);
    press(&mut runtime, Key::Down);
    assert_eq!(at(&runtime).as_deref(), Some("card-1"));
    assert_eq!(runtime.state.card, Some(0));
    press(&mut runtime, Key::Text(" ".into()));
    assert_eq!(runtime.state.card, Some(1));
}

#[test]
fn a_press_chooses_and_nothing_moves_by_it() {
    let mut runtime = window("light");
    let boxes = |runtime: &Runtime<Page>| {
        ["segment-0", "segment-2", "chip-2", "card-0", "card-2"]
            .map(|key| (found(runtime, key).rect, words_of(runtime, key).rect))
    };
    let stood = boxes(&runtime);
    for key in ["segment-2", "chip-2", "card-2"] {
        runtime.click(key);
        rest(&mut runtime);
    }
    let page = &runtime.state;
    assert_eq!((page.on, page.card), (Some(2), Some(2)));
    assert_eq!(page.chips, [true, false, true]);
    assert_eq!(boxes(&runtime), stood);
}

#[test]
fn one_with_a_reason_is_reached_and_says_it_but_is_not_chosen() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.unavailable = true);
    for key in ["segment-1", "chip-1", "card-1"] {
        let one = found(&runtime, key);
        assert!(one.disabled && one.focusable, "{key}");
        assert!((one.opacity - values::DIMMED).abs() < 0.01, "{key}");
        runtime.click(key);
        rest(&mut runtime);
    }
    for key in ["segment-1", "chip-1"] {
        assert_eq!(found(&runtime, key).help.as_deref(), Some(WHY), "{key}");
    }
    let page = &runtime.state;
    assert_eq!((page.on, page.card), (Some(0), Some(0)));
    assert_eq!(page.chips, [true, false, false]);

    // The keyboard, in a window where no press has taken it anywhere.
    let mut runtime = window("light");
    change(&mut runtime, |page| page.unavailable = true);
    press(&mut runtime, Key::Tab);
    press(&mut runtime, Key::Right);
    assert_eq!(at(&runtime).as_deref(), Some("segment-1"));
    for key in [Key::Text(" ".into()), Key::Enter] {
        press(&mut runtime, key);
    }
    assert_eq!(runtime.state.on, Some(0));
    // And the next one is still reached.
    press(&mut runtime, Key::Right);
    press(&mut runtime, Key::Enter);
    assert_eq!(runtime.state.on, Some(2));
}

#[test]
fn switched_off_they_keep_the_keyboard_and_nothing_is_chosen() {
    for turned in [false, true] {
        let mut runtime = window("light");
        change(&mut runtime, |page| page.turned = turned);
        press(&mut runtime, Key::Tab);
        change(&mut runtime, |page| page.disabled = true);
        assert_eq!(at(&runtime).as_deref(), Some("segment-0"));
        for at in 0..3 {
            let one = found(&runtime, &format!("segment-{at}"));
            assert!(one.focusable, "{at}");
            assert!((one.opacity - values::DIMMED).abs() < 0.01, "{at}");
        }
        press(&mut runtime, Key::Right);
        assert_eq!(at(&runtime).as_deref(), Some("segment-1"));
        for key in [Key::Text(" ".into()), Key::Enter] {
            press(&mut runtime, key);
        }
        runtime.click("segment-2");
        rest(&mut runtime);
        assert_eq!(runtime.state.on, Some(0), "{turned}");
    }
}

#[test]
fn without_room_they_go_to_a_next_line_and_long_words_wrap() {
    let mut runtime = window("light");
    for (says, room, fill) in [
        (["Tokens", "Cost", "Sessions"], 150.0, false),
        (["Tokens", "Cost", "Sessions"], 120.0, true),
        (
            ["Project checkout", "New worktree", "Specific checkout"],
            300.0,
            true,
        ),
        (
            [
                "What it does takes more words than there is room for",
                "Cost",
                "Sessions",
            ],
            200.0,
            false,
        ),
        (
            [
                "What it does takes more words than there is room for",
                "Cost",
                "Sessions",
            ],
            200.0,
            true,
        ),
    ] {
        change(&mut runtime, |page| {
            (page.says, page.room, page.fill) = (says, room, fill);
        });
        for (around, one) in [
            ("segments", "segment"),
            ("chips", "chip"),
            ("cards", "card"),
        ] {
            let track = found(&runtime, around).rect;
            assert!(right(track) <= room + 0.01, "{around}, {room}: {track:?}");
            let mut last: Option<[f32; 4]> = None;
            for at in 0..3 {
                let what = format!("{one}-{at}, {room}, {fill}");
                let own = found(&runtime, &format!("{one}-{at}")).rect;
                let words = words_of(&runtime, &format!("{one}-{at}"));
                assert!(right(own) <= right(track) + 0.01, "{what}: {own:?}");
                assert!(foot(own) <= foot(track) + 0.01, "{what}: {own:?}");
                assert!(!words.text_cut, "{what}");
                assert!(words.rect[0] >= own[0] && right(words.rect) <= right(own) + 0.01);
                assert!(words.rect[1] >= own[1] && foot(words.rect) <= foot(own) + 0.01);
                // Beside the one before or under it, never over it.
                if let Some(last) = last {
                    let beside = own[0] >= right(last) - 0.01;
                    assert!(beside || own[1] >= foot(last) - 0.01, "{what}: {own:?}");
                }
                last = Some(own);
            }
        }
    }
}

#[test]
fn in_a_form_they_share_the_whole_room() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.fill = true);
    assert_eq!(found(&runtime, "segments").rect[2], 400.0);
    let wide = [0, 1, 2].map(|at| found(&runtime, &format!("segment-{at}")).rect[2]);
    assert!((wide[0] - wide[1]).abs() < 0.6 && (wide[1] - wide[2]).abs() < 0.6);
    let last = found(&runtime, "segment-2").rect;
    assert!((right(last) - 398.0).abs() < 0.6, "{last:?}");
}

#[test]
fn what_they_are_is_said() {
    let runtime = window("dark");
    for (key, role, name) in [
        ("segments", "radiogroup", "How to show it"),
        ("segment-0", "radio", "Tokens"),
        ("chips", "group", "Days"),
        ("chip-0", "checkbox", "Tokens"),
        ("cards", "radiogroup", "Kind"),
        ("card-0", "radio", "Tokens, What it does"),
    ] {
        let one = found(&runtime, key);
        assert_eq!(one.role, role, "{key}");
        assert_eq!(one.accessible_name.as_deref(), Some(name), "{key}");
    }
    let tree = runtime.accessibility_tree();
    let on = { tree.nodes.iter() }
        .filter(|(_, node)| format!("{:?}", node.toggled()) == "Some(True)")
        .count();
    assert_eq!(on, 3);
}

/// A sign takes the place of the words, and they stay its name and are its tooltip.
#[test]
fn a_sign_keeps_the_words_as_its_name_and_the_height_of_the_segment() {
    let mut runtime = window("light");
    let high = found(&runtime, "segment-1").rect[3];
    change(&mut runtime, |page| page.signs = true);
    let one = found(&runtime, "segment-1");
    assert_eq!(one.accessible_name.as_deref(), Some("Cost"));
    assert!((one.rect[3] - high).abs() < 0.01, "{:?}", one.rect);
    // 14, and beside it 10 and the line, less the 2 that the web app's signs stand nearer.
    assert!((one.rect[2] - 32.0).abs() < 0.01, "{:?}", one.rect);
    let parts = inside(&runtime, "segment-1");
    assert!(parts.iter().all(|one| one.text.is_none()));
    let ink = |runtime: &Runtime<Page>, key: &str| {
        let parts = inside(runtime, key);
        parts.iter().find_map(|one| one.text_color).expect("a sign")
    };
    assert_eq!(ink(&runtime, "segment-0"), runtime.state.words);
    assert_eq!(ink(&runtime, "segment-1"), runtime.state.muted);

    let (x, y) = middle(&runtime, "segment-1");
    runtime.pointer_move(x, y);
    for _ in 0..120 {
        runtime.frame(FRAME);
    }
    let seen = runtime.help_tooltip().map(|(words, _)| words.to_owned());
    assert_eq!(seen.as_deref(), Some("Cost"));
    // The tooltip says the name again, and is not read aloud after it.
    let nodes = runtime.accessibility_tree().nodes;
    let heard = nodes.iter().find(|(_, node)| node.label() == Some("Cost"));
    assert_eq!(heard.expect("it").1.description(), None);
    runtime.click("segment-1");
    rest(&mut runtime);
    assert_eq!(runtime.state.on, Some(1));
}

/// In a bar that has little room they leave more to the words beside them, and are as high.
#[test]
fn snug_ones_are_narrower_and_as_high() {
    let mut runtime = window("light");
    let before = found(&runtime, "segments").rect;
    change(&mut runtime, |page| page.snug = true);
    let after = found(&runtime, "segments").rect;
    assert!((after[3] - before[3]).abs() < 0.01, "{before:?} {after:?}");
    // Three times 5 on both sides, and what smaller words give.
    assert!(after[2] < before[2] - 30.0, "{before:?} {after:?}");
}

/// "Source" is enough to the eye beside "Preview", and not to the ear.
#[test]
fn a_segment_can_have_a_longer_name_than_its_words() {
    let mut runtime = window("light");
    let names = ["Count tokens", "Count the cost", "Count sessions"];
    change(&mut runtime, |page| page.called = Some(names));
    let name = found(&runtime, "segment-1").accessible_name;
    assert_eq!(name.as_deref(), Some("Count the cost"));
    let words = words_of(&runtime, "segment-1").text;
    assert_eq!(words.as_deref(), Some("Cost"));
}

#[test]
fn the_chosen_card_has_its_line_and_its_tick() {
    for theme in ["light", "dark"] {
        let runtime = window(theme);
        let paint = paint(&runtime.state);
        let [on, off] = ["card-0", "card-1"].map(|key| found(&runtime, key));
        assert_eq!(on.border_color, Some(paint.ring()), "{theme}");
        assert_eq!(off.border_color, Some(paint.line), "{theme}");
        let ticks = |key: &str| {
            let all = inside(&runtime, key);
            let drawn = |one: &&ElementInfo| one.text.is_none() && one.text_color.is_some();
            all.iter().filter(drawn).count()
        };
        assert_eq!((ticks("card-0"), ticks("card-1")), (1, 0), "{theme}");
    }
}

/// The ring that is drawn round the element of that key: its width, how far out, its colour.
fn ring_of(runtime: &mut Runtime<Page>, key: &str) -> Option<(f32, f32, Color)> {
    let drawn = runtime.frame_snapshot(0.0);
    let all = runtime.elements();
    let at = all.iter().position(|one| one.key.as_deref() == Some(key));
    { drawn.snapshot.commands.iter() }.find_map(|one| match one {
        PaintCommand::Outline {
            element_index,
            width,
            offset,
            color,
            ..
        } if *element_index == at => Some((*width, *offset, *color)),
        _ => None,
    })
}

#[test]
fn the_keyboard_is_shown_by_a_ring_inside_and_at_rest_nothing_is_drawn() {
    let mut runtime = window("light");
    let ring = Some((values::RING, -values::RING, paint(&runtime.state).ring()));
    for key in ["segment-0", "chip-0", "card-0"] {
        assert_eq!(ring_of(&mut runtime, key), None, "{key}");
        press(&mut runtime, Key::Tab);
        assert_eq!(ring_of(&mut runtime, key), ring, "{key}");
        let more = |_: &usize| runtime.frame(FRAME) || runtime.next_wake().is_some();
        assert_eq!((0..60).filter(more).count(), 0, "{key}");
    }
}
