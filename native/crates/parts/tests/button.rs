//! A button's sizes, colours and states, on Rune's own clock. What it is held against is measured
//! on the web app's own button in a browser: `tests/web/buttons.json`, written by
//! `tools/parts-video/web-buttons.mjs`.

use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, PaintCommand, Runtime, col,
};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::{Paint, values};

static DOT: Icon = Icon {
    name: "test-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="4" fill="currentColor"/>"#,
};

const SIZES: [(&str, Size); 7] = [
    ("micro", Size::Micro),
    ("xs", Size::Xs),
    ("compact", Size::Compact),
    ("sm", Size::Sm),
    ("default", Size::Default),
    ("lg", Size::Lg),
    ("xl", Size::Xl),
];
const SQUARES: [(&str, Square); 6] = [
    ("icon-tiny", Square::Tiny),
    ("icon-micro", Square::Micro),
    ("icon-xs", Square::Xs),
    ("icon-sm", Square::Sm),
    ("icon", Square::Lg),
    ("icon-lg", Square::Xl),
];
const VARIANTS: [(&str, Variant); 6] = [
    ("default", Variant::Default),
    ("secondary", Variant::Secondary),
    ("destructive", Variant::Destructive),
    ("destructive-outline", Variant::DestructiveOutline),
    ("ghost", Variant::Ghost),
    ("ghost-muted", Variant::GhostMuted),
];

/// What the browser said.
fn web() -> Value {
    serde_json::from_str(include_str!("web/buttons.json")).expect("the measured buttons")
}

fn number(value: &Value) -> f32 {
    value.as_f64().unwrap_or_else(|| panic!("{value}")) as f32
}

fn color(value: &Value) -> Color {
    let [r, g, b] = [0, 1, 2].map(|at| value[at].as_u64().expect("a channel") as u8);
    Color::srgb_u8(r, g, b).alpha(number(&value[3]))
}

/// The colours of the page that was measured.
struct Inks {
    ground: Color,
    words: Color,
    muted: Color,
    red: Color,
}

struct Page {
    kit: Kit,
    inks: Inks,
    words: &'static str,
    /// How wide the window lets them be.
    room: f32,
    size: Size,
    square: Square,
    variant: Variant,
    before: bool,
    after: bool,
    keys: Option<&'static str>,
    keys_seen: bool,
    help: Option<&'static str>,
    /// Set on what is built.
    help_later: Option<&'static str>,
    on: bool,
    disabled: bool,
    unavailable: bool,
    busy: bool,
    loading: bool,
    turning: bool,
    icon_color: Option<Color>,
    styled: bool,
    presses: usize,
}

fn paint(page: &Page) -> Paint<'_> {
    Paint {
        kit: &page.kit,
        ground: page.inks.ground,
        raised: page.inks.ground,
        words: page.inks.words,
        muted: page.inks.muted,
        line: page.inks.muted,
        edge: page.inks.muted,
        hover: page.inks.words.alpha(0.06),
        input: page.inks.muted,
        red: page.inks.red,
        styled: page.styled,
    }
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let paint = paint(page);
    let press = |page: &mut Page| page.presses += 1;
    let mut words = Button::new(page.words)
        .variant(page.variant)
        .size(page.size)
        .on(page.on)
        .disabled(page.disabled)
        .unavailable(page.unavailable)
        .busy(page.busy)
        .loading(page.loading)
        .turning(page.turning);
    if page.before {
        words = words.icon(&DOT);
    }
    if page.after {
        words = words.trailing(&DOT);
    }
    if let Some(keys) = page.keys {
        words = words.shortcut(keys);
    }
    if page.keys_seen {
        words = words.show_shortcut();
    }
    if let Some(help) = page.help {
        words = words.help(help);
    }
    let mut alone = IconButton::new(&DOT, "Send it now")
        .variant(page.variant)
        .size(page.square)
        .on(page.on)
        .disabled(page.disabled)
        .unavailable(page.unavailable)
        .busy(page.busy)
        .loading(page.loading)
        .turning(page.turning);
    if let Some(color) = page.icon_color {
        (words, alone) = (words.icon_color(color), alone.icon_color(color));
    }
    if let Some(help) = page.help {
        alone = alone.help(help);
    }
    // What a press does is always there: the button itself has to keep it from being done.
    let [words, alone] = [
        words.build(paint).key("words"),
        alone.build(paint).key("alone"),
    ]
    .map(|one| match page.help_later {
        Some(help) => one.help(help),
        None => one,
    })
    // Return presses too, as everywhere in the app.
    .map(|one| one.on_press(press).press_on_return());
    let narrow = col().w(page.room).items_start();
    col()
        .w_full()
        .h_full()
        .items_start()
        .child(narrow.child(words).child(alone))
}

fn window(theme: &str) -> Runtime<Page> {
    let paint = web()[theme]["paint"].clone();
    let dark = theme == "dark";
    let spec = AppSpec::new("button", (400.0, 300.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || {
        let inks = Inks {
            ground: color(&paint["background"]),
            words: color(&paint["foreground"]),
            muted: color(&paint["muted-foreground"]),
            red: color(&paint["destructive"]),
        };
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: inks.ground,
            fg: inks.words,
            accent: inks.words,
        });
        kit.dark = dark;
        kit.c.danger.fg = color(&paint["destructive-foreground"]);
        Page {
            kit,
            inks,
            words: "Send it",
            room: 400.0,
            size: Size::Default,
            square: Square::Sm,
            variant: Variant::Secondary,
            before: true,
            after: false,
            keys: None,
            keys_seen: false,
            help: None,
            help_later: None,
            on: false,
            disabled: false,
            unavailable: false,
            busy: false,
            loading: false,
            turning: false,
            icon_color: None,
            styled: false,
            presses: 0,
        }
    });
    let mut runtime = host.headless_runtime((400.0, 300.0), Env::new(dark, 1.0));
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

/// How many of the frames of a second ask for one more, at once or at a later time.
fn asked(runtime: &mut Runtime<Page>) -> usize {
    let more = |_: &usize| runtime.frame(FRAME) || runtime.next_wake().is_some();
    (0..60).filter(more).count()
}

fn change(runtime: &mut Runtime<Page>, change: impl FnOnce(&mut Page)) {
    runtime.update(|page, _| change(page));
    rest(runtime);
}

fn found(runtime: &Runtime<Page>, key: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("{key}"))
}

/// The icon and the words inside the element of that key.
fn inside(runtime: &Runtime<Page>, key: &str) -> (Option<ElementInfo>, Option<ElementInfo>) {
    let all = runtime.elements();
    let around = all.iter().position(|one| one.key.as_deref() == Some(key));
    let within = |one: &&ElementInfo| {
        let mut above = one.parent;
        while above.is_some() && above != around {
            above = above.and_then(|at| all[at].parent);
        }
        above.is_some()
    };
    let mut icon = None;
    let mut words = None;
    for one in all.iter().filter(within) {
        if one.text.is_some() {
            words = Some(one.clone());
        } else if one.text_color.is_some() {
            icon = Some(one.clone());
        }
    }
    (icon, words)
}

#[track_caller]
fn near(is: f32, should: &Value, what: &str) {
    let should = number(should);
    assert!(
        (is - should).abs() < 0.02,
        "{what}: {is} instead of {should}"
    );
}

#[test]
fn a_button_has_the_box_of_the_web_apps() {
    let mut runtime = window("light");
    let web = web();
    for (name, size) in SIZES {
        for (place, before, after) in [
            ("plain", false, false),
            ("before", true, false),
            ("after", false, true),
        ] {
            change(&mut runtime, |page| {
                (page.size, page.before, page.after) = (size, before, after);
            });
            let should = &web["sizes"][name][place];
            let what = format!("{name}, {place}");
            let button = found(&runtime, "words");
            let (icon, words) = inside(&runtime, "words");
            let words = words.expect("its words");
            let style = words.text_style.as_ref().expect("their style");
            near(button.rect[3], &should["high"], &what);
            near(button.radius, &should["corner"], &what);
            near(style.size, &should["words"], &what);
            near(style.weight, &should["weight"], &what);
            let left = words.rect[0] - button.rect[0];
            near(left, &should["left"], &what);
            let right = button.rect[2] - left - words.rect[2];
            near(right, &should["right"], &what);
            assert_eq!(icon.is_some(), before || after, "{what}");
            if let Some(icon) = icon {
                near(icon.rect[2], &should["icon"], &what);
                if before {
                    near(icon.rect[0] - button.rect[0], &should["mark"], &what);
                }
            }
        }
    }
}

#[test]
fn words_without_room_are_cut_inside_the_button() {
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        (page.words, page.room) = ("What it does takes more words than fit", 120.0);
    });
    let button = found(&runtime, "words");
    let (icon, words) = inside(&runtime, "words");
    let (icon, words) = (icon.expect("its icon"), words.expect("its words"));
    let right = |one: &ElementInfo| one.rect[0] + one.rect[2];
    assert!(words.text_cut);
    assert_eq!(right(&button), 120.0);
    assert_eq!(icon.rect[0] - button.rect[0], 8.0);
    assert_eq!(icon.rect[2], 16.0);
    assert!(right(&words) <= right(&button) - 9.9);
}

#[test]
fn the_keys_are_seen_behind_the_words_and_fainter() {
    let mut runtime = window("light");
    let plain = found(&runtime, "words").rect[2];
    // Only said, unless asked for.
    change(&mut runtime, |page| page.keys = Some("ctrl+enter"));
    let drawn = |one: &ElementInfo| one.key.as_deref() == Some("shortcut");
    assert!(!runtime.elements().iter().any(drawn));
    assert_eq!(found(&runtime, "words").rect[2], plain);

    change(&mut runtime, |page| page.keys_seen = true);
    let (button, keys) = (found(&runtime, "words"), found(&runtime, "shortcut"));
    let all = runtime.elements();
    let words = all
        .iter()
        .find(|one| one.text.as_deref() == Some("Send it"))
        .expect("the words");
    let right = |one: &ElementInfo| one.rect[0] + one.rect[2];
    let said = keys.text.clone().expect("the keys");
    assert!(!said.is_empty() && said != "ctrl+enter", "{said}");
    assert!(button.rect[2] > plain);
    assert!(right(words) < keys.rect[0] && right(&keys) <= right(&button) - 7.9);
    let ink = |one: &ElementInfo| one.text_color.expect("a colour").a;
    assert!(ink(&keys) < ink(words));

    // Without room the words are cut, never the keys.
    change(&mut runtime, |page| {
        (page.words, page.room) = ("What it does takes more words than fit", 220.0);
    });
    let (button, keys) = (found(&runtime, "words"), found(&runtime, "shortcut"));
    assert_eq!(right(&button), 220.0);
    assert!(!keys.text_cut && right(&keys) <= right(&button) - 7.9);

    // At work, with nothing but the words, neither is seen.
    runtime.update(|page, _| (page.before, page.loading) = (false, true));
    for _ in 0..12 {
        runtime.frame(FRAME);
    }
    assert_eq!(ink(&found(&runtime, "shortcut")), 0.0);
}

#[test]
fn a_warning_has_amber_words_on_a_little_amber() {
    let amber = Color::srgb_u8(120, 75, 0);
    for (theme, share) in [
        ("light", values::WARNING_REST),
        ("dark", values::WARNING_REST_DARK),
    ] {
        let mut runtime = window(theme);
        change(&mut runtime, |page| {
            page.kit.c.warning.fg = amber;
            page.variant = Variant::Warning;
        });
        let ground = runtime.state.inks.ground;
        alike(
            ground_of(&runtime, "words"),
            amber.alpha(share),
            ground,
            theme,
        );
        let (icon, words) = inside(&runtime, "words");
        for one in [icon, words] {
            let ink = one.expect("what is in it").text_color;
            assert_eq!(ink, Some(amber), "{theme}");
        }
    }
}

#[test]
fn an_icon_alone_has_the_box_of_the_web_apps() {
    let mut runtime = window("light");
    let web = web();
    for (name, square) in SQUARES {
        change(&mut runtime, |page| page.square = square);
        let should = &web["squares"][name];
        let button = found(&runtime, "alone");
        let icon = inside(&runtime, "alone").0.expect("its icon");
        near(button.rect[2], &should["wide"], name);
        near(button.rect[3], &should["high"], name);
        near(button.radius, &should["corner"], name);
        near(icon.rect[2], &should["icon"], name);
        near(icon.rect[0] - button.rect[0], &should["mark"], name);
    }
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

/// What is seen of the element: its ground, with what the pointer and a press make of it.
fn ground_of(runtime: &Runtime<Page>, key: &str) -> Color {
    let fill = found(runtime, key).effective_fill;
    fill.unwrap_or(Color::TRANSPARENT)
}

fn middle(runtime: &Runtime<Page>, key: &str) -> (f32, f32) {
    let [x, y, wide, high] = found(runtime, key).rect;
    (x + wide / 2.0, y + high / 2.0)
}

/// Takes the pointer away from everything.
fn leave(runtime: &mut Runtime<Page>) {
    runtime.pointer_move(390.0, 290.0);
    rest(runtime);
}

#[test]
fn a_button_has_the_colours_of_the_web_apps() {
    let web = web();
    for theme in ["light", "dark"] {
        let mut runtime = window(theme);
        for (name, variant) in VARIANTS {
            change(&mut runtime, |page| page.variant = variant);
            for key in ["words", "alone"] {
                let (x, y) = middle(&runtime, key);
                for look in ["rest", "pointer", "held"] {
                    match look {
                        "pointer" => runtime.pointer_move(x, y),
                        "held" => runtime.pointer_down(x, y),
                        _ => {}
                    }
                    rest(&mut runtime);
                    let what = format!("{theme}, {name}, {key}, {look}");
                    let should = &web[theme][name][look];
                    let ground = runtime.state.inks.ground;
                    let fill = ground_of(&runtime, key);
                    alike(fill, color(&should["fill"]), ground, &what);
                    let (icon, words) = inside(&runtime, key);
                    let icon = icon.and_then(|one| one.text_color).expect("its icon");
                    alike(icon, color(&should["icon"]), ground, &what);
                    if let Some(words) = words.and_then(|one| one.text_color) {
                        alike(words, color(&should["words"]), ground, &what);
                    }
                }
                runtime.pointer_up(x, y);
                leave(&mut runtime);
            }
        }
    }
}

/// How much is seen of the ground of a ghost in each picture from now on, until it rests.
fn way(runtime: &mut Runtime<Page>) -> Vec<f32> {
    let mut seen = Vec::new();
    for _ in 0..90 {
        let more = runtime.frame(FRAME);
        seen.push(ground_of(runtime, "words").a);
        if !more {
            break;
        }
    }
    seen
}

#[test]
fn its_ground_comes_and_goes_with_the_pointer_and_a_press() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.variant = Variant::Ghost);
    let (x, y) = middle(&runtime, "words");
    let mut from = 0.0;
    type Act = fn(&mut Runtime<Page>, f32, f32);
    let acts: [(&str, Act, f32); 4] = [
        ("the pointer comes", |on, x, y| on.pointer_move(x, y), 0.06),
        ("it presses", |on, x, y| on.pointer_down(x, y), 0.1),
        ("it lets go", |on, x, y| on.pointer_up(x, y), 0.06),
        ("it goes", |on, _, _| on.pointer_move(390.0, 290.0), 0.0),
    ];
    for (what, act, to) in acts {
        act(&mut runtime, x, y);
        let way = way(&mut runtime);
        let share = |seen: f32| (seen - from) / (to - from);
        // 100 ms are six pictures: near its beginning, about half way in the middle, there at the end.
        assert!(share(way[0]) < 0.35, "{what}: {way:?}");
        assert!((0.3..0.95).contains(&share(way[2])), "{what}: {way:?}");
        assert!((5..=8).contains(&way.len()), "{what}: {way:?}");
        let last = way.last().copied().expect("a picture");
        assert!((last - to).abs() < 0.001, "{what}: {way:?}");
        assert_eq!(asked(&mut runtime), 0, "{what}");
        from = to;
    }
}

#[test]
fn with_reduced_motion_only_its_colour_comes_and_goes() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.variant = Variant::Ghost);
    runtime.set_system_reduced_motion(true);
    let boxes = |runtime: &Runtime<Page>| {
        let (icon, words) = inside(runtime, "words");
        let all = [Some(found(runtime, "words")), icon, words];
        all.map(|one| one.expect("a part of it").rect)
    };
    let stood = boxes(&runtime);
    let (x, y) = middle(&runtime, "words");
    for (act, ground) in [
        (Runtime::pointer_move as fn(&mut _, _, _), 0.06),
        (Runtime::pointer_down, 0.1),
    ] {
        act(&mut runtime, x, y);
        // The web app's changes its colours in the same time with this setting as without it.
        let mut seen = Vec::new();
        for _ in 0..8 {
            runtime.frame(FRAME);
            assert_eq!(boxes(&runtime), stood);
            seen.push(ground_of(&runtime, "words").a);
        }
        assert!(seen[0] < ground && seen.is_sorted(), "{seen:?}");
        for at in [6, 7] {
            assert!((seen[at] - ground).abs() < 0.001, "{seen:?}");
        }
        rest(&mut runtime);
        assert_eq!(asked(&mut runtime), 0);
    }
}

#[test]
fn one_that_is_off_or_at_work_is_dimmed_and_takes_no_press() {
    let mut runtime = window("light");
    for name in ["words", "alone"] {
        runtime.click(name);
        rest(&mut runtime);
    }
    assert_eq!(runtime.state.presses, 2);
    let spinners = |runtime: &Runtime<Page>| {
        let all = runtime.elements();
        all.iter().filter(|one| one.role == "progressbar").count()
    };
    for (disabled, unavailable, loading) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        runtime.update(|page, _| {
            (page.disabled, page.unavailable, page.loading) = (disabled, unavailable, loading);
        });
        runtime.frame(FRAME);
        for name in ["words", "alone"] {
            let what = format!("{name}, {disabled}, {unavailable}, {loading}");
            let button = found(&runtime, name);
            assert!(button.disabled, "{what}");
            // Who is told why it cannot be pressed, or waits for it, has to get there.
            assert_eq!(button.focusable, unavailable || loading, "{what}");
            assert_eq!(button.busy, loading, "{what}");
            assert!((button.layer_opacity - 0.64).abs() < 0.01, "{what}");
            let still = ground_of(&runtime, name);
            let (x, y) = middle(&runtime, name);
            runtime.pointer_move(x, y);
            for _ in 0..10 {
                runtime.frame(FRAME);
            }
            assert_eq!(ground_of(&runtime, name), still, "{what}");
            runtime.click(name);
            if button.focusable {
                for _ in 0..3 {
                    if !found(&runtime, name).focused {
                        runtime.key(rune::KeyEvent::from(rune::Key::Tab));
                        runtime.frame(FRAME);
                    }
                }
                assert!(found(&runtime, name).focused, "{what}");
                for key in [rune::Key::Text(" ".into()), rune::Key::Enter] {
                    runtime.key(rune::KeyEvent::from(key));
                    runtime.frame(FRAME);
                }
            }
        }
        assert_eq!(spinners(&runtime), if loading { 2 } else { 0 });
        assert_eq!(runtime.state.presses, 2);
    }
}

/// Whoever pressed it has the keyboard there, and goes on from there when the work is done. What
/// else switches it off meanwhile, as an empty field, does not take it away either.
#[test]
fn one_whose_own_work_goes_on_keeps_the_keyboard_and_its_words() {
    for (name, off) in [
        ("words", false),
        ("words", true),
        ("alone", false),
        ("alone", true),
    ] {
        let what = format!("{name}, {off}");
        let mut runtime = window("light");
        runtime.update(|_, tx| tx.focus(name, true));
        rest(&mut runtime);
        let press = |runtime: &mut Runtime<Page>| {
            for key in [rune::Key::Text(" ".into()), rune::Key::Enter] {
                runtime.key(rune::KeyEvent::from(key));
                runtime.frame(FRAME);
            }
            runtime.state.presses
        };
        assert_eq!(press(&mut runtime), 2, "{what}");

        change(&mut runtime, |page| {
            (page.busy, page.disabled) = (true, off)
        });
        let button = found(&runtime, name);
        assert!(button.focused && button.disabled && button.busy, "{what}");
        assert!((button.layer_opacity - 0.64).abs() < 0.01, "{what}");
        let all = runtime.elements();
        assert!(all.iter().all(|one| one.role != "progressbar"), "{what}");
        runtime.click(name);
        assert_eq!(press(&mut runtime), 2, "{what}");

        change(&mut runtime, |page| {
            (page.busy, page.disabled) = (false, false)
        });
        let button = found(&runtime, name);
        assert!(button.focused && !button.disabled && !button.busy, "{what}");
        assert_eq!(press(&mut runtime), 4, "{what}");
    }
}

/// What reads the screen aloud says after the name of each of the two.
fn described(runtime: &Runtime<Page>) -> [Option<String>; 2] {
    ["Send it", "Send it now"].map(|name| {
        let nodes = runtime.accessibility_tree().nodes;
        let found = nodes.iter().find(|(_, node)| node.label() == Some(name));
        let (_, node) = found.unwrap_or_else(|| panic!("no {name}"));
        node.description().map(str::to_owned)
    })
}

#[test]
fn its_help_is_read_aloud_unless_it_is_its_name() {
    let mut runtime = window("dark");
    assert_eq!(described(&runtime), [None, None]);
    change(&mut runtime, |page| page.help = Some("It cannot be undone"));
    let said = || Some("It cannot be undone".to_owned());
    assert_eq!(described(&runtime), [said(), said()]);
    change(&mut runtime, |page| page.help = Some("Send it"));
    assert_eq!(described(&runtime), [None, Some("Send it".to_owned())]);
    change(&mut runtime, |page| page.help = Some("Send it now"));
    assert_eq!(described(&runtime), [Some("Send it now".to_owned()), None]);
}

/// A sign alone says its name to the pointer, and what its place knows better instead of it. Words
/// explain themselves.
#[test]
fn a_sign_alone_says_its_name_to_the_pointer() {
    let mut runtime = window("dark");
    let shown = |runtime: &Runtime<Page>| {
        ["Send it", "Send it now"].map(|name| {
            let mut all = runtime.elements().into_iter();
            let found = all.find(|one| one.role == "button" && one.label.as_deref() == Some(name));
            found.unwrap_or_else(|| panic!("no {name}")).help
        })
    };
    assert_eq!(shown(&runtime), [None, Some("Send it now".to_owned())]);
    change(&mut runtime, |page| page.help = Some("It cannot be undone"));
    let more = || Some("It cannot be undone".to_owned());
    assert_eq!(shown(&runtime), [more(), more()]);
    change(&mut runtime, |page| page.help = None);
    change(&mut runtime, |page| page.help_later = Some("It is off"));
    let off = || Some("It is off".to_owned());
    assert_eq!(shown(&runtime), [off(), off()]);
}

/// The keys of one that cannot be used now do nothing: they are not said with the reason, and are
/// seen where they were, so that the button keeps its size.
#[test]
fn one_that_is_unavailable_says_the_reason_without_its_keys() {
    let mut runtime = window("dark");
    change(&mut runtime, |page| {
        (page.keys, page.keys_seen) = (Some("enter"), true);
        page.help = Some("It is off");
    });
    let help = |runtime: &Runtime<Page>| found(runtime, "words").help.unwrap_or_default();
    let wide = |runtime: &Runtime<Page>| found(runtime, "words").rect[2];
    let (said, before) = (help(&runtime), wide(&runtime));
    assert!(
        said.starts_with("It is off") && said != "It is off",
        "{said}"
    );
    change(&mut runtime, |page| page.unavailable = true);
    assert_eq!(help(&runtime), "It is off");
    assert_eq!(described(&runtime)[0].as_deref(), Some("It is off"));
    assert!((wide(&runtime) - before).abs() < 0.01);
}

/// The place that asks for the button often knows only afterwards why it is off, or its keys.
#[test]
fn a_help_that_is_set_on_the_built_button_is_read_aloud_too() {
    let mut runtime = window("dark");
    change(&mut runtime, |page| page.help_later = Some("It is off"));
    let said = || Some("It is off".to_owned());
    assert_eq!(described(&runtime), [said(), said()]);
    change(&mut runtime, |page| page.help_later = Some("Send it"));
    assert_eq!(described(&runtime), [None, None], "it is in both names");
}

#[test]
fn one_that_is_on_looks_held_down() {
    for (_, variant) in VARIANTS {
        let mut runtime = window("dark");
        change(&mut runtime, |page| page.variant = variant);
        let (x, y) = middle(&runtime, "words");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        rest(&mut runtime);
        let held = ground_of(&runtime, "words");
        runtime.pointer_up(x, y);
        leave(&mut runtime);
        change(&mut runtime, |page| page.on = true);
        assert_eq!(ground_of(&runtime, "words"), held, "{variant:?}");
    }
}

#[test]
fn the_keyboard_goes_from_one_to_the_next_and_presses_it() {
    let mut runtime = window("light");
    let at =
        |runtime: &Runtime<Page>| ["words", "alone"].map(|name| found(runtime, name).focus_visible);
    assert_eq!(at(&runtime), [false, false]);
    for (place, seen) in [[true, false], [false, true]].into_iter().enumerate() {
        runtime.key(rune::KeyEvent::from(rune::Key::Tab));
        rest(&mut runtime);
        assert_eq!(at(&runtime), seen);
        runtime.key(rune::KeyEvent::from(rune::Key::Text(" ".into())));
        rest(&mut runtime);
        assert_eq!(runtime.state.presses, place + 1);
    }
}

#[test]
fn one_that_is_set_to_work_in_a_covered_window_asks_for_no_frame() {
    let mut runtime = window("light");
    runtime.set_live_visible(false);
    runtime.update(|page, _| page.loading = true);
    assert_eq!(asked(&mut runtime), 0);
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
fn the_keyboard_is_shown_by_a_ring_inside_its_edge() {
    for theme in ["light", "dark"] {
        let mut runtime = window(theme);
        let ring = Some((values::RING, -values::RING, paint(&runtime.state).ring()));
        for name in ["words", "alone"] {
            assert_eq!(ring_of(&mut runtime, name), None, "{theme}, {name}");
            runtime.key(rune::KeyEvent::from(rune::Key::Tab));
            rest(&mut runtime);
            assert_eq!(ring_of(&mut runtime, name), ring, "{theme}, {name}");
        }
        assert_eq!(ring_of(&mut runtime, "words"), None, "{theme}");
    }
}

/// Where the spinner inside the element of that key is.
fn spinner_in(runtime: &Runtime<Page>, key: &str) -> Option<[f32; 4]> {
    let around = found(runtime, key).rect;
    let mut all = runtime.elements().into_iter();
    all.find(|one| {
        let middle = one.rect[1] + one.rect[3] / 2.0;
        one.role == "progressbar" && middle > around[1] && middle < around[1] + around[3]
    })
    .map(|one| one.rect)
}

#[test]
fn at_work_it_keeps_its_box_and_its_words_their_place() {
    for (_, size) in SIZES {
        for (before, after) in [(false, false), (true, false), (false, true), (true, true)] {
            for turning in [false, true] {
                let mut runtime = window("light");
                change(&mut runtime, |page| {
                    (page.size, page.before, page.after) = (size, before, after);
                });
                let (icon, words) = inside(&runtime, "words");
                let stood = found(&runtime, "words").rect;
                let words = words.expect("its words").rect;
                runtime.update(|page, _| {
                    (page.loading, page.turning) = (!turning, turning);
                });
                for _ in 0..12 {
                    runtime.frame(FRAME);
                }
                let what = format!("{size:?}, {before}, {after}, {turning}");
                assert_eq!(found(&runtime, "words").rect, stood, "{what}");
                let now = inside(&runtime, "words").1.expect("its words");
                assert_eq!(now.rect, words, "{what}");
                let plain = !before && !after;
                let seen = now.text_color.expect("their colour").a > 0.0;
                assert_eq!(seen, !plain, "{what}");
                let spinner = spinner_in(&runtime, "words").expect("its spinner");
                if plain {
                    let middle = |rect: [f32; 4]| rect[0] + rect[2] / 2.0;
                    assert!((middle(spinner) - middle(stood)).abs() < 0.51, "{what}");
                } else if before != after {
                    let icon = icon.expect("its icon").rect;
                    assert!((spinner[0] - icon[0]).abs() < 0.01, "{what}");
                    assert!((spinner[2] - icon[2]).abs() < 0.01, "{what}");
                }
            }
        }
    }
}

#[test]
fn the_keyboard_stays_on_one_that_begins_to_work() {
    let mut runtime = window("light");
    runtime.key(rune::KeyEvent::from(rune::Key::Tab));
    rest(&mut runtime);
    for loading in [true, false] {
        runtime.update(|page, _| page.loading = loading);
        for _ in 0..12 {
            runtime.frame(FRAME);
        }
        let button = found(&runtime, "words");
        assert!(button.focused && button.focus_visible, "{loading}");
        assert_eq!(button.busy, loading);
    }
}

#[test]
fn one_that_gives_up_what_turns_in_it_is_still_pressed() {
    let mut runtime = window("light");
    runtime.update(|page, _| page.turning = true);
    runtime.frame(FRAME);
    for (at, name) in ["words", "alone"].into_iter().enumerate() {
        let button = found(&runtime, name);
        assert!(
            button.busy && button.focusable && !button.disabled,
            "{name}"
        );
        assert!((button.layer_opacity - 1.0).abs() < 0.01, "{name}");
        assert!(spinner_in(&runtime, name).is_some(), "{name}");
        runtime.click(name);
        runtime.frame(FRAME);
        assert_eq!(runtime.state.presses, at + 1);
    }
}

#[test]
fn an_icon_with_a_colour_of_its_own_keeps_it_under_the_pointer() {
    let mut runtime = window("light");
    let red = runtime.state.inks.red;
    change(&mut runtime, |page| {
        (page.variant, page.icon_color) = (Variant::GhostMuted, Some(red));
    });
    for name in ["words", "alone"] {
        for _ in 0..2 {
            let icon = inside(&runtime, name).0.expect("its icon");
            assert_eq!(icon.text_color, Some(red), "{name}");
            let (x, y) = middle(&runtime, name);
            runtime.pointer_move(x, y);
            rest(&mut runtime);
        }
        leave(&mut runtime);
    }
}

/// A warning behind the words. With an icon before them the colour is that one's.
#[test]
fn an_icon_behind_the_words_has_the_colour_where_it_is_the_only_one() {
    let mut runtime = window("light");
    let red = runtime.state.inks.red;
    change(&mut runtime, |page| {
        (page.variant, page.icon_color) = (Variant::GhostMuted, Some(red));
        (page.before, page.after) = (false, true);
    });
    for _ in 0..2 {
        let icon = inside(&runtime, "words").0.expect("its icon");
        assert_eq!(icon.text_color, Some(red));
        let (x, y) = middle(&runtime, "words");
        runtime.pointer_move(x, y);
        rest(&mut runtime);
    }
    leave(&mut runtime);
    change(&mut runtime, |page| page.before = true);
    // The last of the two is the one behind.
    let icon = inside(&runtime, "words").0.expect("its icon");
    assert_eq!(icon.text_color, Some(runtime.state.inks.muted));
}

#[test]
fn a_muted_one_that_is_on_has_the_usual_words_with_a_style_too() {
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        (page.variant, page.styled) = (Variant::GhostMuted, true);
    });
    let ink = |runtime: &Runtime<Page>| {
        let words = inside(runtime, "words").1.expect("its words");
        words.text_color
    };
    assert_ne!(ink(&runtime), Some(runtime.state.kit.c.text_base));
    change(&mut runtime, |page| page.on = true);
    assert_eq!(ink(&runtime), Some(runtime.state.kit.c.text_base));
}
