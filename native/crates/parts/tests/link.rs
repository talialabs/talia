//! Words alone that are pressed, on Rune's own clock, held against the web app's own
//! `InlineButton` as a browser draws it: `tests/web/buttons.json`, written by
//! `tools/parts-video/web-buttons.mjs`.

use rune::text::measure_line_metrics;
use rune::tok::TextStyle;
use rune::{
    App as Host, AppSpec, Color, Cx, El, ElementInfo, Env, Icon, PaintCommand, Runtime, col,
};
use rune_kit::{Kit, PaletteSeed};
use serde_json::Value;
use talia_native_parts::link::{Link, Tone};
use talia_native_parts::{Paint, values};

static DOT: Icon = Icon {
    name: "test-dot",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="4" fill="currentColor"/>"#,
};
const TONES: [(&str, Tone); 4] = [
    ("default", Tone::Default),
    ("muted", Tone::Muted),
    ("destructive", Tone::Destructive),
    ("picker", Tone::Picker),
];
/// Those of the words around it in the page that was measured.
const FONT: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
const FRAME: f64 = 1.0 / 60.0;

struct Page {
    kit: Kit,
    /// The ground, the words, the muted ones and the red.
    inks: [Color; 4],
    words: &'static str,
    name: Option<&'static str>,
    ink: Option<Color>,
    room: f32,
    tone: Tone,
    icon_color: Option<Color>,
    help: Option<&'static str>,
    disabled: bool,
    unavailable: bool,
    presses: usize,
}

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

fn paint(page: &Page) -> Paint<'_> {
    let [ground, words, muted, red] = page.inks;
    Paint {
        kit: &page.kit,
        ground,
        raised: ground,
        words,
        muted,
        line: muted,
        edge: muted,
        hover: words.alpha(0.06),
        input: muted,
        red,
        styled: false,
    }
}

fn view(page: &Page, _: &mut Cx<Page>) -> El {
    let mut link = Link::new(page.words)
        .font(FONT)
        .tone(page.tone)
        .icon(&DOT)
        .disabled(page.disabled)
        .unavailable(page.unavailable);
    if let Some(color) = page.icon_color {
        link = link.icon_color(color);
    }
    if let Some(ink) = page.ink {
        link = link.ink(ink);
    }
    if let Some(name) = page.name {
        link = link.name(name);
    }
    if let Some(help) = page.help {
        link = link.help(help);
    }
    let link = link.build(paint(page)).key("link");
    let link = link.on_press(|page: &mut Page| page.presses += 1);
    let room = col().w(page.room).items_start().child(link);
    col().w_full().h_full().items_start().child(room)
}

fn window(theme: &str) -> Runtime<Page> {
    let paint = web()[theme]["paint"].clone();
    let dark = theme == "dark";
    let spec = AppSpec::new("link", (400.0, 300.0), || unreachable!(), view);
    let host = Host::new_with(spec, move || {
        let names = [
            "background",
            "foreground",
            "muted-foreground",
            "destructive",
        ];
        let inks = names.map(|name| color(&paint[name]));
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: inks[0],
            fg: inks[1],
            accent: inks[1],
        });
        kit.dark = dark;
        Page {
            kit,
            inks,
            words: "Send it",
            name: None,
            ink: None,
            room: 400.0,
            tone: Tone::Default,
            icon_color: None,
            help: None,
            disabled: false,
            unavailable: false,
            presses: 0,
        }
    });
    let mut runtime = host.headless_runtime((400.0, 300.0), Env::new(dark, 1.0));
    rest(&mut runtime);
    runtime
}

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

fn link(runtime: &Runtime<Page>) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.key.as_deref() == Some("link"))
        .expect("the link")
}

fn words(runtime: &Runtime<Page>) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.text.is_some()).expect("its words")
}

fn icon(runtime: &Runtime<Page>) -> ElementInfo {
    let mut all = runtime.elements().into_iter();
    all.find(|one| one.text.is_none() && one.text_color.is_some())
        .expect("its icon")
}

/// The line under the words: the one thing in it that is one point high.
fn line(runtime: &Runtime<Page>) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| (one.rect[3] - 1.0).abs() < 0.01)
}

#[track_caller]
fn near(is: f32, should: &Value, what: &str) {
    let should = number(should);
    assert!((is - should).abs() < 0.02, "{what}: {is} for {should}");
}

/// The same to the eye over this ground: within a step or two of a screen's eight bits.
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

fn point_at(runtime: &mut Runtime<Page>) -> (f32, f32) {
    let [x, y, wide, high] = link(runtime).rect;
    let at = (x + wide / 2.0, y + high / 2.0);
    runtime.pointer_move(at.0, at.1);
    at
}

#[test]
fn it_has_the_box_of_the_web_apps_and_its_line() {
    let web = web();
    for (name, tone) in TONES {
        let mut runtime = window("light");
        change(&mut runtime, |page| page.tone = tone);
        let should = &web["links"][name];
        let (link, words, icon) = (link(&runtime), words(&runtime), icon(&runtime));
        let style = words.text_style.as_ref().expect("their style");
        near(link.rect[3], &should["high"], name);
        near(style.size, &should["words"], name);
        near(style.weight, &should["weight"], name);
        near(icon.rect[0] - link.rect[0], &should["left"], name);
        let gap = words.rect[0] - icon.rect[0] - icon.rect[2];
        near(gap, &should["gap"], name);
        let right = |one: &ElementInfo| one.rect[0] + one.rect[2];
        near(right(&link) - right(&words), &should["right"], name);

        let line = line(&runtime).expect("the line under the words");
        near(line.rect[3], &should["thick"], name);
        assert_eq!([line.rect[0], line.rect[2]], [words.rect[0], words.rect[2]]);
        // A browser and Rune round what the letters stand on to another whole point. The line is
        // exactly as far below that.
        let foot = measure_line_metrics("Send it", FONT, None)[0]
            .baseline
            .round();
        let below = number(&should["line"]) - number(&should["foot"]);
        assert_eq!(line.rect[1] - words.rect[1] - foot, below, "{name}");
    }
}

#[test]
fn it_has_the_colours_of_the_web_apps_and_a_line_under_the_pointer_at_once() {
    let web = web();
    for theme in ["light", "dark"] {
        for (name, tone) in TONES {
            let mut runtime = window(theme);
            change(&mut runtime, |page| page.tone = tone);
            let ground = runtime.state.inks[0];
            for look in ["rest", "pointer"] {
                if look == "pointer" {
                    point_at(&mut runtime);
                    // One picture: nothing of it moves.
                    runtime.frame(FRAME);
                }
                let what = format!("{theme}, {name}, {look}");
                let should = &web[theme][format!("link-{name}")][look];
                for (one, part) in [(words(&runtime), "words"), (icon(&runtime), "icon")] {
                    let ink = one.text_color.expect("a colour");
                    alike(ink, color(&should[part]), ground, &what);
                }
                let seen = line(&runtime).expect("the line").opacity;
                let drawn = should["line"] == "underline";
                assert_eq!(seen, if drawn { 1.0 } else { 0.0 }, "{what}");
            }
        }
    }
}

#[test]
fn a_press_and_the_keyboard_do_what_it_says_but_not_while_it_is_off() {
    let mut runtime = window("light");
    let press = |runtime: &mut Runtime<Page>| {
        let (x, y) = point_at(runtime);
        runtime.pointer_down(x, y);
        runtime.pointer_up(x, y);
        rest(runtime);
        runtime.key(rune::KeyEvent::from(rune::Key::Tab));
        rest(runtime);
        runtime.key(rune::KeyEvent::from(rune::Key::Text(" ".into())));
        rest(runtime);
        runtime.state.presses
    };
    assert_eq!(press(&mut runtime), 2);
    // The line belongs to the words: a press on it is one on them.
    let [x, y, wide, high] = line(&runtime).expect("the line").rect;
    runtime.pointer_move(x + wide / 2.0, y + high / 2.0);
    runtime.pointer_down(x + wide / 2.0, y + high / 2.0);
    runtime.pointer_up(x + wide / 2.0, y + high / 2.0);
    rest(&mut runtime);
    assert_eq!(runtime.state.presses, 3);
    change(&mut runtime, |page| page.disabled = true);
    assert_eq!(press(&mut runtime), 3);
    assert!(line(&runtime).is_none());
    assert!((link(&runtime).opacity - values::DIMMED).abs() < 0.001);
}

#[test]
fn while_it_is_unavailable_it_has_no_line_and_keeps_the_keyboard() {
    let mut runtime = window("light");
    change(&mut runtime, |page| page.unavailable = true);
    point_at(&mut runtime);
    rest(&mut runtime);
    let link = link(&runtime);
    assert!(line(&runtime).is_none());
    assert!((link.opacity - values::DIMMED).abs() < 0.001);
    assert!(link.focusable);
}

#[test]
fn words_without_room_are_cut_and_the_line_ends_with_them() {
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        (page.words, page.room) = ("What it does takes more words than fit", 120.0);
    });
    let (words, line) = (words(&runtime), line(&runtime).expect("the line"));
    assert!(words.text_cut);
    assert_eq!(link(&runtime).rect[2], 120.0);
    assert_eq!([line.rect[0], line.rect[2]], [words.rect[0], words.rect[2]]);
}

#[test]
fn an_icon_with_a_colour_of_its_own_keeps_it_under_the_pointer() {
    let green = Color::srgb_u8(0, 130, 60);
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        (page.tone, page.icon_color) = (Tone::Muted, Some(green));
    });
    point_at(&mut runtime);
    rest(&mut runtime);
    assert_eq!(icon(&runtime).text_color, Some(green));
}

#[test]
fn words_with_a_colour_of_their_own_keep_it_and_give_it_to_the_line() {
    let green = Color::srgb_u8(0, 130, 60);
    let mut runtime = window("light");
    change(&mut runtime, |page| {
        (page.tone, page.ink) = (Tone::Muted, Some(green));
    });
    assert_eq!(words(&runtime).text_color, Some(green));
    point_at(&mut runtime);
    rest(&mut runtime);
    assert_eq!(words(&runtime).text_color, Some(green));
    let line = line(&runtime).expect("the line");
    assert_eq!((line.fill, line.opacity), (green, 1.0));
}

#[test]
fn it_is_read_aloud_with_its_words_or_the_name_it_was_given() {
    let mut runtime = window("light");
    let named = |runtime: &Runtime<Page>, name: &str| {
        let nodes = runtime.accessibility_tree().nodes;
        nodes
            .iter()
            .filter(|(_, node)| node.label() == Some(name))
            .count()
    };
    assert_eq!(named(&runtime, "Send it"), 1);
    change(&mut runtime, |page| page.name = Some("Send the letter"));
    assert_eq!(named(&runtime, "Send the letter"), 1);
    // The words themselves are not read a second time.
    assert_eq!(named(&runtime, "Send it"), 0);
    assert_eq!(words(&runtime).text.as_deref(), Some("Send it"));
}

/// The ring that is drawn round it: its width, how far out, its colour.
fn ring(runtime: &mut Runtime<Page>) -> Option<(f32, f32, Color)> {
    let drawn = runtime.frame_snapshot(0.0);
    let all = runtime.elements();
    let at = all
        .iter()
        .position(|one| one.key.as_deref() == Some("link"));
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
fn the_keyboard_is_shown_by_a_ring_beside_its_box() {
    for theme in ["light", "dark"] {
        let mut runtime = window(theme);
        let should = Some((values::RING, 0.0, paint(&runtime.state).ring()));
        assert_eq!(ring(&mut runtime), None, "{theme}");
        runtime.key(rune::KeyEvent::from(rune::Key::Tab));
        rest(&mut runtime);
        assert_eq!(ring(&mut runtime), should, "{theme}");
    }
}

#[test]
fn its_help_is_read_aloud_unless_it_is_its_name() {
    let mut runtime = window("dark");
    let said = |runtime: &Runtime<Page>| {
        let nodes = runtime.accessibility_tree().nodes;
        let found = nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Send it"));
        found
            .expect("the link")
            .1
            .description()
            .map(str::to_owned)
            .filter(|said| !said.is_empty())
    };
    assert_eq!(said(&runtime), None);
    change(&mut runtime, |page| page.help = Some("It cannot be undone"));
    assert_eq!(said(&runtime).as_deref(), Some("It cannot be undone"));
    change(&mut runtime, |page| page.help = Some("Send it"));
    assert_eq!(said(&runtime), None);
}
