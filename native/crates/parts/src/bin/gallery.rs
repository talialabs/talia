//! Every part in the states it can be in, to look at, and the changes of the videos, stepped on
//! a clock of its own. Only for work on the parts: no build for a person has it.
//!
//! `parts-gallery` opens a window, or draws without one with Rune's own flags (`--list-scenes`,
//! `--scene list --snap list.png`). `parts-gallery record <scene> <directory>` plays each change
//! of a scene of `tools/parts-video/scenes` and writes, moment by moment, the picture and where
//! each row, knob or message is and how large the surface is. `parts-gallery states <directory>` draws every part in every
//! state (`gallery/states.rs`).

use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

use rune::tok::TextStyle;
use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{App as Host, AppSpec, Color, Cx, El, Icon, Tx, col, el, row, text};
use rune_kit::{Kit, PaletteSeed};
use serde_json::{Value, json};
use talia_native_parts::badge::{self, Badge, Tone};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::keys::Keys;
use talia_native_parts::list::{Line, Moves, Rows};
use talia_native_parts::news::News;
use talia_native_parts::news::comes_and_goes;
use talia_native_parts::surface::Surface;
use talia_native_parts::values::{
    CARD, CONTROL, CONTROL_HIGH, GROW_WIDE, INPUT, INPUT_DARK, RED, RED_DARK, ROW_HIGH, SCRIM,
    SCRIM_DARK, glide,
};
use talia_native_parts::{Paint, checkbox, fold, list, notice, switch};

#[path = "gallery/states.rs"]
mod states;

const THREADS: &str = include_str!("../../../../tools/parts-video/scenes/threads.json");
const SWITCH: &str = include_str!("../../../../tools/parts-video/scenes/switch.json");
const MESSAGES: &str = include_str!("../../../../tools/parts-video/scenes/messages.json");
/// The moments of a second that are kept.
const RATE: f64 = 120.0;
/// Pixels to a point, as the web's side is drawn.
const SCALE: f32 = 2.0;

/// Ground, raised, words, muted, line.
const LIGHT: [&str; 5] = ["#f7f7f7", "#fdfdfd", "#171717", "#636363", "#dcdcdc"];
const DARK: [&str; 5] = ["#161616", "#202020", "#ededed", "#a3a3a3", "#303030"];

type Face = (String, [f32; 2]);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Shown {
    #[default]
    List,
    Switches,
    Messages,
    /// What folds, what a row shows under the pointer, and the offer to undo.
    Lines,
    /// The box that changes its size, at the foot of the window.
    Surface,
    /// Every kind and size of a button.
    Buttons,
    /// Every kind and size of a badge, and the keys.
    Badges,
    /// One part alone, for its picture.
    Piece,
}

/// The places that move by themselves when they ask (`news`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    List,
    Messages,
    Surface,
}

/// The chevron of a line that folds, pointing right.
static CHEVRON: Icon = Icon {
    name: "parts-chevron",
    view: 16.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"><path d="M6.25 4.25L10 8l-3.75 3.75"/></g>"#,
};

struct Gallery {
    kit: Kit,
    dark: bool,
    shown: Shown,
    /// What each row says (its project, title and machine) and each message (its title and text).
    words: HashMap<String, [String; 3]>,
    rows: Vec<String>,
    sizes: Sizes,
    /// The switches of the video, each with whether it is on.
    on: Vec<(String, bool)>,
    /// What stands beside each switch.
    beside: HashMap<String, String>,
    list: Rows,
    /// The messages over the window, the newest first.
    messages: Vec<String>,
    /// The part that stands alone.
    piece: states::Piece,
    surface: Surface,
    /// What is in the surface: its words, which name it, and its size. Nothing takes it away.
    face: Option<Face>,
    news: News<Place>,
}

impl Gallery {
    fn new(dark: bool, scene: &Value, switches: &Value, messages: &Value) -> Self {
        let beside = switches["titles"].as_object().into_iter().flatten();
        let words = [scene, messages].into_iter();
        let words = words
            .flat_map(|scene| scene["titles"].as_object().into_iter().flatten())
            .map(|(id, lines)| (id.clone(), [0, 1, 2].map(|at| string(&lines[at]))))
            .collect();
        let colors = colors(dark);
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: colors[0],
            fg: colors[2],
            accent: color("#1b4ed8"),
        });
        // As the app has it (`look.rs`), and as it dresses its boxes.
        kit.c.scrim = Color::BLACK.alpha(if dark { SCRIM_DARK } else { SCRIM });
        checkbox::dress(&mut kit, colors[2], colors[1], colors[4]);
        Self {
            kit,
            dark,
            shown: Shown::default(),
            words,
            rows: strings(&scene["rows"]),
            sizes: Sizes {
                card: number(&scene["rowHeight"]),
                above: number(&scene["cardTop"]),
                pitch: number(&scene["pitch"]),
            },
            on: scene_switches(switches),
            beside: beside
                .map(|(name, lines)| (name.clone(), string(&lines[1])))
                .collect(),
            list: Rows::default(),
            messages: Vec::new(),
            piece: states::Piece::default(),
            surface: Surface::default(),
            face: None,
            news: News::default(),
        }
    }

    fn paint(&self) -> Paint<'_> {
        let [ground, raised, words, muted, line] = colors(self.dark);
        Paint {
            kit: &self.kit,
            ground,
            raised,
            words,
            muted,
            line,
            hover: words.alpha(0.06),
            input: if self.dark {
                Color::WHITE.alpha(INPUT_DARK)
            } else {
                color(INPUT)
            },
            red: color(if self.dark { RED_DARK } else { RED }),
            styled: false,
        }
    }

    /// As news from a server bring another list: nobody pressed, and the list asks to move.
    fn change(&mut self, rows: Vec<String>, tx: &mut Tx) {
        if self.rows != rows {
            self.news.ask(Place::List, tx, list::curve());
        }
        self.rows = rows;
    }

    /// As a message comes or goes by itself.
    fn tell(&mut self, messages: Vec<String>, tx: &mut Tx) {
        if self.messages != messages {
            self.news.ask(Place::Messages, tx, notice::curve());
        }
        self.messages = messages;
    }

    /// As news put other content into the surface, or take it away.
    fn fill(&mut self, face: Option<Face>, tx: &mut Tx) {
        self.news.ask(Place::Surface, tx, glide(GROW_WIDE));
        self.face = face;
    }
}

/// The content of the surface as a scene gives it: words, width and height, or nothing.
fn face(value: &Value) -> Option<Face> {
    let words = value[0].as_str()?.to_owned();
    Some((words, [number(&value[1]), number(&value[2])]))
}

/// The surface on the line 20 above the window's foot, in the middle.
fn surface(page: &Gallery, cx: &mut Cx<Gallery>) -> El {
    let paint = page.paint();
    let foot = cx.window_size().1 - 20.0;
    let content = page.face.as_ref().map(|(words, [width, height])| {
        let said = text(words.clone())
            .font(SMALL)
            .color(paint.words)
            .max_lines(1);
        let inside = col().w(*width).h(*height).items_center().justify_center();
        (words.as_str(), inside.child(said))
    });
    let frame = col().fill(paint.raised).border(1.0, paint.line);
    let surface = page.surface.draw(cx, "surface", frame, 16.0, content);
    col()
        .w_full()
        .child(col().h(foot))
        .child(page.news.moves(&Place::Surface, surface))
}

/// The lines of a card, as the web's side has them.
const SMALL: TextStyle = TextStyle::new(12.0, 400.0).lh(18.0);
const TITLE: TextStyle = TextStyle::new(14.0, 500.0).lh(22.0);

/// A card of one height, and the place it has in the list, which is higher.
#[derive(Clone, Copy)]
struct Sizes {
    card: f32,
    above: f32,
    pitch: f32,
}

fn thread_row(paint: Paint<'_>, id: &str, words: &[String; 3], sizes: Sizes) -> El {
    let [project, title, machine] = words;
    let line = |words: &str, style: TextStyle, color: Color| {
        text(words.to_owned()).font(style).color(color).max_lines(1)
    };
    let card = col()
        .h(sizes.card)
        .px(10.0)
        .py(9.0)
        .radius(10.0)
        .border(1.0, paint.line)
        .fill(paint.raised)
        .label(id.to_owned())
        .role("listitem")
        .child(line(project, SMALL, paint.muted))
        .child(line(title, TITLE, paint.words))
        .child(line(machine, SMALL, paint.muted));
    col().h(sizes.pitch).pt(sizes.above).child(card)
}

fn threads(page: &Gallery) -> El {
    let sizes = page.sizes;
    let lines = { page.rows.iter() }.map(|row| Line::new(row.as_str(), sizes.pitch));
    let how = if page.news.asked(&Place::List) {
        Moves::Near
    } else {
        Moves::Lands
    };
    let moves = page.list.place(lines, how);
    let ids = page.rows.clone();
    let (keyed, drawn) = (page.list.from(0), page.list.from(0));
    let rows = col()
        .key("list")
        .growth(rune::GrowthSpec::default())
        .scroll_anchor_off_top()
        .virtual_rows(
            ids.len(),
            sizes.pitch,
            move |_: &Gallery, at| keyed.key(at).into(),
            move |page: &Gallery, at| {
                let id = &ids[at];
                let words = page.words.get(id).cloned().unwrap_or_default();
                drawn.row(at, thread_row(page.paint(), id, &words, sizes))
            },
        );
    let scroll = col().key("scroll");
    let scroll = if moves {
        page.news.moves(&Place::List, scroll)
    } else {
        scroll.instant_changes()
    };
    page.list.viewport(
        scroll
            .grow(1.0)
            .min_h(0.0)
            .px(8.0)
            .pt(8.0)
            .scroll(rune::ScrollSpec {
                stick_bottom: false,
            })
            .child(el().key("top").h(0.0))
            .child(rows),
        [8.0; 2],
    )
}

/// The switches of the video, one above the other.
fn switches(page: &Gallery) -> El {
    let paint = page.paint();
    let rows = page.on.iter().enumerate().map(|(at, (name, on))| {
        let turn =
            switch::switch(paint, *on)
                .label(name.clone())
                .on_press(move |page: &mut Gallery| {
                    if let Some((_, on)) = page.on.get_mut(at) {
                        *on = !*on;
                    }
                });
        row().gap(12.0).h(18.0).items_center().child(turn).child(
            text(page.beside.get(name).cloned().unwrap_or_default())
                .font(TextStyle::new(13.0, 400.0))
                .color(paint.words)
                .max_lines(1),
        )
    });
    col().padding(16.0).gap(12.0).children(rows)
}

/// How far the stack of messages stands from the window's edge, as the app's does.
const INSET: f32 = 16.0;

fn message(paint: Paint<'_>, id: &str, words: &[String; 3]) -> El {
    let [_, title, about] = words;
    let card = col()
        .key(format!("message-{id}"))
        .w_full()
        .px(12.0)
        .py(10.0)
        .gap(2.0)
        .radius(CARD)
        .border(1.0, paint.line)
        .fill(paint.raised)
        .box_shadow(paint.float())
        .role("status")
        .label(id.to_owned())
        .child(
            text(title.clone())
                .font(TITLE)
                .color(paint.words)
                .max_lines(1),
        )
        .child(
            text(about.clone())
                .font(SMALL)
                .color(paint.muted)
                .max_lines(3),
        );
    notice::message(card, INSET)
}

/// Over the window, at its edge. As in the app, the stack's box goes with its last message.
fn messages(page: &Gallery, window: f32) -> Option<El> {
    let cards = page.messages.iter().map(|id| {
        let words = page.words.get(id).cloned().unwrap_or_default();
        message(page.paint(), id, &words)
    });
    (!page.messages.is_empty()).then(|| {
        notice::stack(comes_and_goes(col().key("messages")), INSET)
            .pin(None, Some(52.0), Some(INSET), None)
            .w(360.0_f32.min(window - 2.0 * INSET))
            .gap(12.0)
            .children(cards)
    })
}

/// A line of a list, which shows what it has for the pointer while the pointer is on it.
fn line_of(paint: Paint<'_>, name: &str) -> El {
    row()
        .key(name.to_owned())
        .w_full()
        .h(ROW_HIGH)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(CONTROL)
        .hover_fill(paint.hover)
        .focusable(true)
        .child(
            text(name.to_owned())
                .font(SMALL)
                .color(paint.words)
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
}

/// A line that folds, with its chevron.
fn folds(paint: Paint<'_>, name: &str, open: bool) -> El {
    let chevron = fold::chevron(&CHEVRON, 12.0, paint.muted, open);
    line_of(paint, name).expanded(open).child(chevron)
}

/// The count at the end of a line, and the button that comes where it is.
fn corner(paint: Paint<'_>) -> El {
    let count = text("3").font(SMALL).color(paint.muted);
    let button = el()
        .size(CONTROL_HIGH, CONTROL_HIGH)
        .radius(CONTROL)
        .center()
        .role("button")
        .label("New")
        .hover_fill(paint.hover)
        .child(text("+").font(TITLE).color(paint.muted));
    el().w(CONTROL_HIGH)
        .h(CONTROL_HIGH)
        .child(list::under(row().h(CONTROL_HIGH).center()).child(count))
        .child(list::over(row().absolute(0.0, 0.0)).child(button))
}

fn offer_line(paint: Paint<'_>) -> El {
    notice::offer(row().key("offer"))
        .h(ROW_HIGH)
        .px(8.0)
        .items_center()
        .child(text("Settled · Undo").font(SMALL).color(paint.words))
}

fn lines(page: &Gallery) -> El {
    let paint = page.paint();
    let long = "A folder that is open, with a name too long to stand whole on its line";
    col()
        .padding(8.0)
        .gap(4.0)
        .child(folds(paint, "A folder that is shut", false))
        .child(folds(paint, long, true))
        .child(line_of(paint, "Point at this line").child(corner(paint)))
        .child(offer_line(paint))
}

/// Each kind of button, with the name its pictures have.
const VARIANTS: [(&str, Variant); 7] = [
    ("default", Variant::Default),
    ("secondary", Variant::Secondary),
    ("outline", Variant::Outline),
    ("ghost", Variant::Ghost),
    ("ghost-muted", Variant::GhostMuted),
    ("destructive", Variant::Destructive),
    ("destructive-outline", Variant::DestructiveOutline),
];
const SIZES: [Size; 7] = [
    Size::Micro,
    Size::Xs,
    Size::Compact,
    Size::Sm,
    Size::Default,
    Size::Lg,
    Size::Xl,
];
const SQUARES: [Square; 6] = [
    Square::Tiny,
    Square::Micro,
    Square::Xs,
    Square::Sm,
    Square::Lg,
    Square::Xl,
];

/// Each kind plain, with an icon, with an arrow, on, switched off and at work, with words and as an
/// icon alone; under them each size.
fn buttons(paint: Paint<'_>) -> El {
    let line = || row().gap(8.0).items_center();
    let kinds = VARIANTS.map(|(name, variant)| {
        let words = Button::new("Send it").variant(variant);
        let alone = IconButton::new(&CHEVRON, "Send it").variant(variant);
        let all = [
            words.clone(),
            words.clone().icon(&CHEVRON),
            words.clone().trailing(&CHEVRON),
            words.clone().on(true),
            words.clone().disabled(true),
            words.loading(true),
        ];
        let icons = [
            alone.clone(),
            alone.clone().on(true),
            alone.clone().disabled(true),
            alone.loading(true),
        ];
        let named = text(name).font(SMALL).color(paint.muted).w(120.0);
        line()
            .child(named)
            .children(all.map(|one| one.build(paint)))
            .children(icons.map(|one| one.build(paint)))
    });
    let words = Button::new("Send it")
        .variant(Variant::Secondary)
        .icon(&CHEVRON);
    let sizes = SIZES.map(|size| words.clone().size(size).build(paint));
    let alone = IconButton::new(&CHEVRON, "Send it").variant(Variant::Secondary);
    let squares = SQUARES.map(|size| alone.clone().size(size).build(paint));
    col()
        .padding(16.0)
        .gap(10.0)
        .children(kinds)
        .child(line().children(sizes))
        .child(line().children(squares))
}

/// Each badge in its three sizes, with an icon and as a count, and the keys of both systems.
fn badges(paint: Paint<'_>) -> El {
    let line = || row().gap(8.0).items_center();
    let named = |name| text(name).font(SMALL).color(paint.muted).w(120.0);
    let kinds = [
        ("plain", "Draft", Tone::Plain),
        ("outline", "Private", Tone::Outline),
        ("of", "Failed", Tone::Of(paint.red)),
        (
            "label",
            "good first issue",
            Tone::Label(Some(color("#c02060"))),
        ),
    ];
    let kinds = kinds.map(|(name, words, tone)| {
        let one = Badge::new(words).tone(tone);
        let sizes = [badge::Size::Small, badge::Size::Default, badge::Size::Large];
        line()
            .child(named(name))
            .children(sizes.map(|size| one.clone().size(size).build(paint)))
            .child(one.icon(&CHEVRON).build(paint))
            .children(["1", "128"].map(|count| Badge::new(count).tone(tone).build(paint)))
    });
    let long = "A label with a name too long to stand whole in a row";
    let long = Badge::new(long).tone(Tone::Label(Some(color("#1b4ed8"))));
    let bindings: [&[&str]; 5] = [
        &["⇧", "⌘", "N"],
        &["⌘", "Enter"],
        &["Ctrl", "Shift", "N"],
        &["Ctrl", "+"],
        &["Esc"],
    ];
    let floats = bindings.map(|caps| Keys::new(caps.iter().copied()).build(paint));
    let alone = bindings.map(|caps| Keys::new(caps.iter().copied()).alone().build(paint));
    let keys = |name, keys: [El; 5]| line().gap(16.0).child(named(name)).children(keys);
    col()
        .padding(16.0)
        .gap(10.0)
        .children(kinds)
        .child(line().child(named("long")).child(long.build(paint)))
        .child(keys("keys", floats))
        .child(keys("keys alone", alone))
}

fn view(page: &Gallery, cx: &mut Cx<Gallery>) -> El {
    page.news.begin();
    let window = col().w_full().h_full().fill(page.paint().ground);
    let window = match page.shown {
        Shown::List => window.child(threads(page)),
        Shown::Switches => window.child(switches(page)),
        Shown::Messages => window.children(messages(page, cx.window_size().0)),
        Shown::Lines => window.child(lines(page)),
        Shown::Surface => window.child(surface(page, cx)),
        Shown::Buttons => window.child(buttons(page.paint())),
        Shown::Badges => window.child(badges(page.paint())),
        Shown::Piece => window.child(states::view(page)),
    };
    page.news.window(window)
}

fn host(dark: bool, threads: Value, switches: Value, messages: Value) -> Host<Gallery> {
    let size = (number(&threads["width"]), number(&threads["height"]));
    let spec = AppSpec {
        scenes: &[
            ("list", |page: &mut Gallery| page.shown = Shown::List),
            ("list-long", |page| {
                for lines in page.words.values_mut() {
                    lines[1] = format!("{} {} {}", lines[1], lines[1], lines[1]);
                }
            }),
            ("switch", |page| page.shown = Shown::Switches),
            ("messages", |page| {
                page.shown = Shown::Messages;
                page.messages = vec!["saved".to_owned(), "long".to_owned()];
            }),
            ("lines", |page| page.shown = Shown::Lines),
            ("buttons", |page| page.shown = Shown::Buttons),
            ("badges", |page| page.shown = Shown::Badges),
        ],
        poll: Some(|page, _, _| {
            page.news.over();
            false
        }),
        ..AppSpec::new("parts", size, || unreachable!("the state is given"), view)
    };
    Host::new_with(spec, move || {
        Gallery::new(dark, &threads, &switches, &messages)
    })
}

/// Where each row is from the top of the list's box, each knob from the left of its track, and each
/// message from the left of the window.
fn places(stepper: &HeadlessStepper<Gallery>) -> Vec<Value> {
    let all = stepper.runtime().elements();
    let top = all
        .iter()
        .find(|one| one.key.as_deref() == Some("scroll"))
        .map_or(0.0, |one| one.rect[1]);
    let rows = { all.iter() }
        .filter(|one| one.role == "listitem")
        .map(|one| {
            json!({
                "row": one.label,
                "ghost": one.exiting,
                "top": one.rect[1] - top,
                "height": one.rect[3],
                "opacity": one.opacity,
            })
        });
    let knobs = { all.iter().enumerate() }
        .filter(|(_, one)| one.role == "switch")
        .filter_map(|(at, track)| {
            let knob = all.iter().rfind(|one| one.parent == Some(at))?;
            Some(json!({
                "row": track.label,
                "ghost": false,
                "top": knob.rect[0] - track.rect[0],
                "height": knob.rect[3],
                "opacity": knob.opacity,
                "track": [track.rect[2], track.rect[3]],
                "knob": [knob.rect[2], knob.rect[3]],
            }))
        });
    let messages = { all.iter() }
        .filter(|one| one.role == "status")
        .map(|one| {
            json!({
                "row": one.label,
                "ghost": one.exiting,
                "top": one.rect[0],
                "height": one.rect[3],
                "opacity": one.opacity,
            })
        });
    // The surface's width, height and bottom edge, each as a row of the table.
    let surface = { all.iter() }
        .filter(|one| one.key.as_deref() == Some("surface"))
        .flat_map(|one| {
            let [_, y, width, height] = one.rect;
            [("width", width), ("height", height), ("foot", y + height)].map(|(row, size)| {
                json!({
                    "row": row,
                    "ghost": one.exiting,
                    "top": size,
                    "opacity": one.opacity,
                })
            })
        });
    rows.chain(knobs).chain(messages).chain(surface).collect()
}

/// The picture of this moment as raw RGBA, and where the rows are in it.
fn take(
    stepper: &mut HeadlessStepper<Gallery>,
    folder: &Path,
    frames: &mut Vec<Value>,
    at: f64,
) -> Result<(), Box<dyn Error>> {
    let picture = stepper.read_rgba_buffer()?;
    let name = format!(
        "{:03}-{}x{}.rgba",
        frames.len(),
        picture.width,
        picture.height
    );
    std::fs::write(folder.join(name), &picture.bytes)?;
    frames.push(json!({ "at": at, "rows": places(stepper) }));
    Ok(())
}

/// Frames until nothing moves.
fn rest(stepper: &mut HeadlessStepper<Gallery>) -> Result<(), Box<dyn Error>> {
    for _ in 0..RATE as usize {
        stepper.step_frame()?;
    }
    Ok(())
}

/// How many frames of the second after everything has settled are still asked for: a part at rest
/// asks for none.
fn asked(stepper: &mut HeadlessStepper<Gallery>) -> u32 {
    let runtime = stepper.runtime_mut();
    let mut frames = 0;
    for at in 0..2 * 60 {
        runtime.frame(1.0 / 60.0);
        // The first second is for what still moves to come to an end.
        frames += u32::from(at >= 60 && (runtime.animating() || runtime.next_wake().is_some()));
    }
    frames
}

/// The middle of the switch of this name.
fn switch_at(stepper: &HeadlessStepper<Gallery>, name: &str) -> Result<(f32, f32), Box<dyn Error>> {
    let all = stepper.runtime().elements();
    let one = all
        .iter()
        .find(|one| one.role == "switch" && one.label.as_deref() == Some(name))
        .ok_or_else(|| format!("no switch is called {name}"))?;
    let [x, y, wide, high] = one.rect;
    Ok((x + wide / 2.0, y + high / 2.0))
}

/// The scene is read now, so that this side and the web's cannot play different ones.
fn record(file: &Path, out: &Path, dark: bool) -> Result<(), Box<dyn Error>> {
    let scene: Value = serde_json::from_str(&std::fs::read_to_string(file)?)?;
    let (mut threads, mut switches) = (self::scene(THREADS), self::scene(SWITCH));
    let mut messages = self::scene(MESSAGES);
    let shown = match scene["name"].as_str() {
        Some("threads") => {
            threads = scene.clone();
            Shown::List
        }
        Some("switch") => {
            switches = scene.clone();
            Shown::Switches
        }
        Some("messages") => {
            messages = scene.clone();
            Shown::Messages
        }
        Some("surface") => Shown::Surface,
        name => {
            let known = "threads, switch, messages, surface";
            return Err(format!("no video is called {name:?}: {known}").into());
        }
    };
    let until = f64::from(number(&scene["until"]));
    let size = (number(&scene["width"]), number(&scene["height"]));
    let config = HeadlessStepperConfig {
        size: Some(size),
        scale: SCALE,
        fps: RATE,
        dark,
        ..HeadlessStepperConfig::default()
    };
    let mut stepper = host(dark, threads, switches, messages).headless_stepper(config)?;
    let mut before = scene.clone();
    let mut changes = Vec::new();
    for step in scene["steps"].as_array().into_iter().flatten() {
        let id = string(&step["id"]);
        let folder = out.join(&id);
        std::fs::create_dir_all(&folder)?;
        // The state before comes without a movement.
        stepper.update(|page, _| {
            page.shown = shown;
            match shown {
                Shown::List => page.rows = strings(&before["rows"]),
                Shown::Switches => page.on = scene_switches(&before),
                Shown::Messages => page.messages = strings(&before["shown"]),
                Shown::Surface => page.face = face(&before["content"]),
                Shown::Lines | Shown::Buttons | Shown::Badges | Shown::Piece => {}
            }
        });
        rest(&mut stepper)?;
        let mut frames = Vec::new();
        take(&mut stepper, &folder, &mut frames, -1000.0 / RATE)?;
        // A press of the person's, which goes down at once and is let go `held` later; else as
        // an answer of a server: nobody pressed.
        let press = match step["press"].as_str() {
            Some(name) => Some(switch_at(&stepper, name)?),
            None => None,
        };
        let held = step["held"].as_f64().unwrap_or_default();
        let mut down = press.is_some();
        if let Some((x, y)) = press {
            stepper.runtime_mut().pointer_move(x, y);
            stepper.runtime_mut().pointer_down(x, y);
        }
        stepper.update(|page, tx| match shown {
            Shown::List => page.change(strings(&step["rows"]), tx),
            Shown::Switches if press.is_none() => {
                for ((_, on), next) in page
                    .on
                    .iter_mut()
                    .zip(step["on"].as_array().into_iter().flatten())
                {
                    *on = next.as_bool().unwrap_or_default();
                }
            }
            Shown::Messages => page.tell(strings(&step["shown"]), tx),
            Shown::Surface => page.fill(face(&step["content"]), tx),
            Shown::Switches | Shown::Lines | Shown::Buttons | Shown::Badges | Shown::Piece => {}
        });
        before = step.clone();
        before["switches"] = scene["switches"].clone();
        // A second change while the first is still moving.
        let mut then = step.get("then");
        if let Some(then) = then {
            before["content"] = then["content"].clone();
        }
        for count in 0.. {
            let at = f64::from(count) * 1000.0 / RATE;
            if at > until + 0.01 {
                break;
            }
            // The first moment is the one of the change itself.
            stepper.step_by(if count == 0 { 0.0 } else { 1.0 / RATE })?;
            if let Some((x, y)) = press.filter(|_| down && at + 0.01 >= held) {
                down = false;
                stepper.runtime_mut().pointer_up(x, y);
                stepper.step_by(0.0)?;
            }
            if let Some(next) = then.filter(|next| at + 0.01 >= f64::from(number(&next["at"]))) {
                then = None;
                stepper.update(|page, tx| page.fill(face(&next["content"]), tx));
                stepper.step_by(0.0)?;
            }
            take(&mut stepper, &folder, &mut frames, at)?;
        }
        let asked = asked(&mut stepper);
        changes.push(json!({ "id": id, "what": step["what"], "frames": frames, "asked": asked }));
    }
    std::fs::write(out.join("measured.json"), Value::from(changes).to_string())?;
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (file, out, dark) = match args[..] {
        ["record", file, out] => (file, out, false),
        ["record", file, out, "--dark"] => (file, out, true),
        ["record", ..] => {
            eprintln!("parts-gallery record <scene.json> <directory> [--dark]");
            return ExitCode::from(2);
        }
        ["states", out] => return done(states::record(Path::new(out), "")),
        ["states", out, only] => return done(states::record(Path::new(out), only)),
        // Everything else is Rune's: a window, or its flags without one.
        _ => {
            host(false, scene(THREADS), scene(SWITCH), scene(MESSAGES)).run();
            return ExitCode::SUCCESS;
        }
    };
    done(record(Path::new(file), Path::new(out), dark))
}

fn done(result: Result<(), Box<dyn Error>>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("parts-gallery: {error}");
            ExitCode::FAILURE
        }
    }
}

fn scene(source: &str) -> Value {
    serde_json::from_str(source).unwrap_or_default()
}

fn scene_switches(scene: &Value) -> Vec<(String, bool)> {
    let on = scene["on"].as_array().into_iter().flatten();
    { strings(&scene["switches"]).into_iter() }
        .zip(on.map(|one| one.as_bool().unwrap_or_default()))
        .collect()
}

fn colors(dark: bool) -> [Color; 5] {
    (if dark { DARK } else { LIGHT }).map(color)
}

fn color(name: &str) -> Color {
    rune::hex(name).unwrap_or(Color::BLACK)
}

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().map(string).collect()
}

#[expect(clippy::cast_possible_truncation, reason = "a small size")]
fn number(value: &Value) -> f32 {
    value.as_f64().unwrap_or_default() as f32
}
