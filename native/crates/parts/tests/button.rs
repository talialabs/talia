//! A button's sizes, colours and states, on Rune's own clock. What it is held against is measured
//! on the web app's own button in a browser: `tests/web/buttons.json`, written by
//! `tools/parts-video/web-buttons.mjs`.

use rune::{App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Runtime, col};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::Paint;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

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
    on: bool,
    disabled: bool,
    unavailable: bool,
    loading: bool,
    presses: usize,
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let paint = Paint {
        kit: &page.kit,
        ground: page.inks.ground,
        raised: page.inks.ground,
        words: page.inks.words,
        muted: page.inks.muted,
        line: page.inks.muted,
        hover: page.inks.words.alpha(0.06),
        input: page.inks.muted,
        red: page.inks.red,
        styled: false,
    };
    let press = |page: &mut Page| page.presses += 1;
    let mut words = Button::new(page.words)
        .variant(page.variant)
        .size(page.size)
        .on(page.on)
        .disabled(page.disabled)
        .unavailable(page.unavailable)
        .loading(page.loading);
    if page.before {
        words = words.icon(&DOT);
    }
    if page.after {
        words = words.trailing(&DOT);
    }
    let alone = IconButton::new(&DOT, "Send it now")
        .variant(page.variant)
        .size(page.square)
        .on(page.on)
        .disabled(page.disabled)
        .unavailable(page.unavailable)
        .loading(page.loading);
    let [words, alone] = [
        words.build(paint).key("words"),
        alone.build(paint).key("alone"),
    ]
    .map(|one| {
        if page.unavailable {
            one
        } else {
            one.on_press(press)
        }
    });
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
            on: false,
            disabled: false,
            unavailable: false,
            loading: false,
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
fn with_reduced_motion_nothing_of_it_moves() {
    let mut runtime = window("light");
    runtime.set_system_reduced_motion(true);
    let boxes = |runtime: &Runtime<Page>| {
        let (icon, words) = inside(runtime, "words");
        let all = [Some(found(runtime, "words")), icon, words];
        all.map(|one| one.expect("a part of it").rect)
    };
    let stood = boxes(&runtime);
    let (x, y) = middle(&runtime, "words");
    for act in [Runtime::pointer_move, Runtime::pointer_down] {
        act(&mut runtime, x, y);
        for _ in 0..8 {
            runtime.frame(FRAME);
            assert_eq!(boxes(&runtime), stood);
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
            // Who is told why it cannot be pressed has to get there.
            assert_eq!(button.focusable, unavailable, "{what}");
            assert!((button.layer_opacity - 0.64).abs() < 0.01, "{what}");
            let still = ground_of(&runtime, name);
            let (x, y) = middle(&runtime, name);
            runtime.pointer_move(x, y);
            for _ in 0..10 {
                runtime.frame(FRAME);
            }
            assert_eq!(ground_of(&runtime, name), still, "{what}");
            runtime.click(name);
        }
        assert_eq!(spinners(&runtime), if loading { 2 } else { 0 });
        assert_eq!(runtime.state.presses, 2);
    }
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
