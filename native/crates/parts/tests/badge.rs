//! A badge's and a key's boxes and colours. What they are held against is measured on the web app's
//! own badge and refurnish's key in a browser: `tests/web/badges.json`, written by
//! `tools/parts-video/web-badges.mjs`.

use rune::a11y::Role;
use rune::{App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, Runtime, col, row};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::Paint;
use talia_native_parts::badge::{Badge, Size, Tone};
use talia_native_parts::keys::Keys;

static DOT: Icon = Icon {
    name: "test-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="4" fill="currentColor"/>"#,
};

const SIZES: [(&str, Size); 3] = [
    ("sm", Size::Small),
    ("default", Size::Default),
    ("lg", Size::Large),
];
const LONG: &str = "A label somebody gave a name that is longer than there is room for";

/// What the browser said.
fn web() -> Value {
    serde_json::from_str(include_str!("web/badges.json")).expect("the measured badges")
}

fn number(value: &Value) -> f32 {
    value.as_f64().unwrap_or_else(|| panic!("{value}")) as f32
}

fn color(value: &Value) -> Color {
    let [r, g, b] = [0, 1, 2].map(|at| value[at].as_u64().expect("a channel") as u8);
    Color::srgb_u8(r, g, b).alpha(number(&value[3]))
}

/// A colour the script names as the web writes it.
fn hex(value: &Value) -> Color {
    let all = value.as_str().expect("a colour").trim_start_matches('#');
    let part = |at: usize| u8::from_str_radix(&all[at..at + 2], 16).expect("two digits");
    Color::srgb_u8(part(0), part(2), part(4))
}

struct Page {
    kit: Kit,
    ground: Color,
    words: Color,
    muted: Color,
    badge: Badge,
    keys: Keys,
    /// How wide the window lets them be.
    room: f32,
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let paint = Paint {
        kit: &page.kit,
        ground: page.ground,
        raised: page.ground,
        words: page.words,
        muted: page.muted,
        line: page.muted,
        edge: page.muted,
        hover: page.words.alpha(0.06),
        input: page.muted,
        red: page.muted,
        styled: false,
    };
    col()
        .w_full()
        .h_full()
        .items_start()
        .child(
            row()
                .w(page.room)
                .child(page.badge.clone().build(paint).key("badge")),
        )
        .child(
            row()
                .w(page.room)
                .child(page.keys.clone().build(paint).key("keys")),
        )
}

/// `paint` is whose colours: the web app's page, or the one of refurnish the key was measured on.
fn window(theme: &str, paint: &str) -> Runtime<Page> {
    let paint = web()[theme][paint].clone();
    let dark = theme == "dark";
    let spec = AppSpec::new("badge", (400.0, 300.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || {
        let [ground, words, muted] =
            ["background", "foreground", "muted"].map(|name| color(&paint[name]));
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
            badge: Badge::new("Draft"),
            keys: Keys::new(["Ctrl", "N"]),
            room: 400.0,
        }
    });
    let mut runtime = host.headless_runtime((400.0, 300.0), Env::new(dark, 1.0));
    rest(&mut runtime);
    runtime
}

/// Neither moves, so neither asks for a frame once it is drawn.
fn rest(runtime: &mut Runtime<Page>) {
    for _ in 0..10 {
        if !runtime.frame(1.0 / 60.0) && runtime.next_wake().is_none() {
            return;
        }
    }
    panic!("it never comes to rest");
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

/// What stands right in the element of that key.
fn within(runtime: &Runtime<Page>, key: &str) -> Vec<ElementInfo> {
    let all = runtime.elements();
    let around = all.iter().position(|one| one.key.as_deref() == Some(key));
    all.iter()
        .filter(|one| one.parent.is_some() && one.parent == around)
        .cloned()
        .collect()
}

fn words_of(runtime: &Runtime<Page>, words: &str) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.text.as_deref() == Some(words))
        .unwrap_or_else(|| panic!("{words}"))
}

fn right(one: &ElementInfo) -> f32 {
    one.rect[0] + one.rect[2]
}

#[track_caller]
fn near(is: f32, should: &Value, what: &str) {
    let should = number(should);
    assert!(
        (is - should).abs() < 0.02,
        "{what}: {is} instead of {should}"
    );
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

#[test]
fn a_badge_has_the_box_of_the_web_apps() {
    let mut runtime = window("light", "paint");
    let web = web();
    for (name, size) in SIZES {
        let should = &web["badges"][name];
        change(&mut runtime, |page| {
            page.badge = Badge::new("Draft").size(size).icon(&DOT);
        });
        let badge = found(&runtime, "badge");
        let inside = within(&runtime, "badge");
        let [icon, words] = &inside[..] else {
            panic!("{name}: {} things in it", inside.len());
        };
        near(badge.rect[3], &should["high"], name);
        near(badge.radius, &should["corner"], name);
        near(icon.rect[0] - badge.rect[0], &should["left"], name);
        near(icon.rect[2], &should["icon"], name);
        near(icon.opacity, &should["seen"], name);
        near(words.rect[0] - right(icon), &should["between"], name);
        near(right(&badge) - right(words), &should["right"], name);
        let style = words.text_style.as_ref().expect("a style");
        near(style.size, &should["words"], name);
        near(style.weight, &should["weight"], name);

        // One digit stands in a square.
        change(&mut runtime, |page| page.badge = Badge::new("1").size(size));
        let count = found(&runtime, "badge");
        near(count.rect[2], &should["least"], name);
        near(count.rect[3], &should["high"], name);
    }
}

#[test]
fn a_badge_has_the_colours_of_the_web_apps() {
    let web = web();
    for theme in ["light", "dark"] {
        let mut runtime = window(theme, "paint");
        for (name, tone) in [
            ("plain", Tone::Plain),
            ("tone", Tone::Of(hex(&web["tone"]))),
            ("label", Tone::Label(Some(hex(&web["label"])))),
        ] {
            change(&mut runtime, |page| {
                page.badge = Badge::new("Draft").tone(tone);
            });
            let what = format!("{theme}, {name}");
            let should = &web[theme][name];
            let ground = runtime.state.ground;
            let fill = found(&runtime, "badge").fill;
            alike(fill, color(&should["fill"]), ground, &what);
            let words = words_of(&runtime, "Draft").text_color.expect("a colour");
            alike(words, color(&should["words"]), ground, &what);
        }
        // A label without a colour looks as the plain one.
        change(&mut runtime, |page| {
            page.badge = Badge::new("Draft").tone(Tone::Label(None));
        });
        let fill = found(&runtime, "badge").fill;
        let should = color(&web[theme]["plain"]["fill"]);
        alike(fill, should, runtime.state.ground, theme);
        // With a line there is no ground, and the words are those of the plain one.
        change(&mut runtime, |page| {
            page.badge = Badge::new("Draft").tone(Tone::Outline);
        });
        let badge = found(&runtime, "badge");
        assert_eq!(badge.fill.a, 0.0, "{theme}");
        assert_eq!(badge.border_color, Some(runtime.state.muted), "{theme}");
        assert_eq!(badge.rect[3], 18.0, "the line is counted in");
        let words = words_of(&runtime, "Draft").text_color.expect("a colour");
        let should = color(&web[theme]["plain"]["words"]);
        alike(words, should, runtime.state.ground, theme);
    }
}

#[test]
fn only_a_label_from_outside_is_cut() {
    let mut runtime = window("light", "paint");
    for color in [None, Some(Color::srgb_u8(192, 32, 96))] {
        change(&mut runtime, |page| {
            page.badge = Badge::new(LONG).tone(Tone::Label(color));
        });
        let (badge, words) = (found(&runtime, "badge"), words_of(&runtime, LONG));
        assert_eq!(badge.rect[2], 160.0, "{color:?}");
        assert!(words.text_cut && right(&words) <= right(&badge) - 3.9);
    }

    // With less room than that, it is as wide as there is room.
    change(&mut runtime, |page| page.room = 90.0);
    let (badge, words) = (found(&runtime, "badge"), words_of(&runtime, LONG));
    assert_eq!(badge.rect[2], 90.0);
    assert!(words.text_cut && right(&words) <= right(&badge) - 3.9);

    // A name of another look is cut where its place says so, and does not give way before that.
    change(&mut runtime, |page| {
        page.badge = Badge::new(LONG).tone(Tone::Outline).cut_at(112.0);
    });
    let (badge, words) = (found(&runtime, "badge"), words_of(&runtime, LONG));
    assert_eq!(badge.rect[2], 112.0);
    assert!(words.text_cut && right(&words) <= right(&badge) - 3.9);

    // What the app itself says stays whole.
    change(&mut runtime, |page| {
        (page.badge, page.room) = (Badge::new("This device"), 20.0);
    });
    let (badge, words) = (found(&runtime, "badge"), words_of(&runtime, "This device"));
    assert!(!words.text_cut && right(&words) <= right(&badge) - 3.9);
}

#[test]
fn a_key_has_the_look_of_the_tooltips() {
    let web = web();
    let should = &web["keys"];
    for theme in ["light", "dark"] {
        let mut runtime = window(theme, "key-paint");
        let caps = within(&runtime, "keys");
        let [held, letter] = &caps[..] else {
            panic!("{} keys", caps.len());
        };
        let words = words_of(&runtime, "Ctrl");
        near(held.rect[3], &should["high"], "how high");
        near(letter.rect[2], &should["least"], "one letter");
        near(words.rect[0] - held.rect[0], &should["left"], "beside it");
        near(letter.rect[0] - right(held), &should["between"], "between");
        near(held.radius, &should["floats"], "the corner");
        let style = words.text_style.as_ref().expect("a style");
        near(style.size, &should["words"], "the words");
        near(style.weight, &should["weight"], "their weight");
        let ground = runtime.state.ground;
        let key = &web[theme]["key"];
        alike(held.fill, color(&key["fill"]), ground, theme);
        let ink = words.text_color.expect("a colour");
        alike(ink, color(&key["words"]), ground, theme);

        change(&mut runtime, |page| page.keys = page.keys.clone().alone());
        near(
            within(&runtime, "keys")[0].radius,
            &should["alone"],
            "the corner by itself",
        );
    }
}

/// What a screen reader comes by: each thing's role and words.
fn heard(runtime: &Runtime<Page>) -> Vec<(Role, String)> {
    let nodes = runtime.accessibility_tree().nodes.into_iter();
    nodes
        .filter_map(|(_, node)| {
            let words = node.label().or_else(|| node.value())?.to_owned();
            Some((node.role(), words)).filter(|(_, words)| !words.is_empty())
        })
        .collect()
}

#[test]
fn a_binding_is_drawn_as_its_keys_and_heard_once() {
    let mut runtime = window("light", "paint");
    for (caps, name) in [
        (&["⇧", "⌘", "N"][..], "Shift Command N"),
        (&["⌃", "⌥", "←"], "Control Option Left"),
        (&["⌘", "Enter"], "Command Enter"),
        (&["⌘", "↵"], "Command Enter"),
        (&["⌘", "⌫"], "Command Delete"),
        (&["Ctrl", "Shift", "N"], "Ctrl Shift N"),
        (&["Ctrl", "+"], "Ctrl Plus"),
        (&["Esc"], "Esc"),
        // In a narrow row a whole binding stands in one cap, and is said as the same keys.
        (&["⇧⌘N"], "Shift Command N"),
        (&["⌘+"], "Command Plus"),
        (&["Ctrl+Shift+N"], "Ctrl Shift N"),
        (&["Ctrl++"], "Ctrl Plus"),
        (&["+"], "Plus"),
        // And several keys that are held with the same ones, as the sheet of shortcuts has them.
        (&["⌥⌘ ← ↑ → ↓"], "Option Command Left Up Right Down"),
        (&["Ctrl+Alt ← →"], "Ctrl Alt Left Right"),
        (&["⌘ + -"], "Command Plus -"),
        (&["Ctrl +"], "Ctrl Plus"),
        (&["Ctrl+Alt Home End"], "Ctrl Alt Home End"),
    ] {
        change(&mut runtime, |page| {
            page.keys = Keys::new(caps.iter().copied());
        });
        let from = found(&runtime, "keys").rect[1];
        let drawn: Vec<String> = { runtime.elements().into_iter() }
            .filter(|one| one.rect[1] >= from)
            .filter_map(|one| one.text)
            .collect();
        assert_eq!(drawn, caps, "{name}");
        assert_eq!(within(&runtime, "keys").len(), caps.len(), "{name}");
        // The badge beside them is words, and the keys one picture with nothing in it.
        let heard = heard(&runtime);
        let keys: Vec<_> = { heard.iter() }
            .filter(|(role, _)| *role == Role::Image)
            .collect();
        assert_eq!(keys, [&(Role::Image, name.to_owned())], "{heard:?}");
        assert!(heard.iter().any(|(_, words)| words == "Draft"), "{heard:?}");
        let again = |words: &String| caps.contains(&words.as_str());
        let twice = { heard.iter() }.any(|(role, words)| *role != Role::Image && again(words));
        assert!(!twice, "{name}: {heard:?}");
    }
}

/// What the pointer shows once it has rested on these words.
fn help_on(runtime: &mut Runtime<Page>, words: &str) -> Option<String> {
    let [x, y, wide, high] = words_of(runtime, words).rect;
    runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
    for _ in 0..60 {
        runtime.frame(1.0 / 60.0);
    }
    runtime.help_tooltip().map(|(words, _)| words.to_owned())
}

#[test]
fn a_badge_short_for_more_says_it_at_length_and_once() {
    let mut runtime = window("light", "paint");
    let long = "iOS not available. Not set up on this machine.";
    change(&mut runtime, |page| {
        page.badge = Badge::new("No iOS").help(long);
    });
    let heard = heard(&runtime);
    let badge = (Role::Note, long.to_owned());
    assert!(heard.contains(&badge), "{heard:?}");
    let short = heard.iter().any(|(_, words)| words == "No iOS");
    assert!(!short, "{heard:?}");
    assert_eq!(help_on(&mut runtime, "No iOS").as_deref(), Some(long));
}

#[test]
fn a_label_that_is_cut_shows_its_whole_name_to_the_pointer() {
    for color in [None, Some(Color::srgb_u8(192, 32, 96))] {
        for (words, help) in [("bug", None), (LONG, Some(LONG))] {
            let mut runtime = window("light", "paint");
            change(&mut runtime, |page| {
                page.badge = Badge::new(words).tone(Tone::Label(color));
            });
            assert_eq!(help_on(&mut runtime, words).as_deref(), help, "{color:?}");
        }
    }
}
