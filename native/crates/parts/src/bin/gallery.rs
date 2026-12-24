//! Every part in the states it can be in, to look at, and the changes of the videos, stepped on
//! a clock of its own. Only for work on the parts: no build for a person has it.
//!
//! `parts-gallery` opens a window, or draws without one with Rune's own flags (`--list-scenes`,
//! `--scene list --snap list.png`). `parts-gallery record <scene> <directory>` plays each change
//! of a scene of `tools/parts-video/scenes` and writes, moment by moment, the picture and where
//! each row or knob is.

use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

use rune::tok::TextStyle;
use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{App as Host, AppSpec, Color, Cx, El, Tx, col, el, text};
use rune_kit::{Kit, PaletteSeed};
use serde_json::{Value, json};
use talia_native_parts::{Paint, list, news, switch};

const THREADS: &str = include_str!("../../../../tools/parts-video/scenes/threads.json");
const SWITCH: &str = include_str!("../../../../tools/parts-video/scenes/switch.json");
/// The moments of a second that are kept.
const RATE: f64 = 120.0;
/// Pixels to a point, as the web's side is drawn.
const SCALE: f32 = 2.0;

/// Ground, raised, words, muted, line.
const LIGHT: [&str; 5] = ["#f7f7f7", "#fdfdfd", "#171717", "#636363", "#dcdcdc"];
const DARK: [&str; 5] = ["#161616", "#202020", "#ededed", "#a3a3a3", "#303030"];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Shown {
    #[default]
    List,
    Switches,
}

struct Gallery {
    kit: Kit,
    dark: bool,
    shown: Shown,
    /// What each row says: its project, title and machine.
    words: HashMap<String, [String; 3]>,
    rows: Vec<String>,
    sizes: Sizes,
    /// The switches of the video, each with whether it is on.
    on: Vec<(String, bool)>,
    /// What stands beside each switch.
    beside: HashMap<String, String>,
    /// How often each row has gone to another place among the others.
    moved: HashMap<String, usize>,
    /// The next drawing moves the list and nothing beside it.
    moves: bool,
}

impl Gallery {
    fn new(dark: bool, scene: &Value, switches: &Value) -> Self {
        let beside = switches["titles"].as_object().into_iter().flatten();
        let words = scene["titles"].as_object().into_iter().flatten();
        let words = words
            .map(|(id, lines)| (id.clone(), [0, 1, 2].map(|at| string(&lines[at]))))
            .collect();
        let colors = colors(dark);
        Self {
            kit: Kit::from_palette(PaletteSeed {
                bg: colors[0],
                fg: colors[2],
                accent: color("#1b4ed8"),
            }),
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
            moved: HashMap::new(),
            moves: false,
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
        }
    }

    /// As news from a server bring another list: nobody pressed, and the list asks to move.
    fn change(&mut self, rows: Vec<String>, tx: &mut Tx) {
        let change = list::change(&self.rows, &rows);
        if let Some(change) = change.filter(|it| it.fading <= list::MOST) {
            for row in change.crossing {
                *self.moved.entry(row).or_default() += 1;
            }
            news::move_with(tx, list::curve());
            tx.keep_on_screen("top");
            self.moves = true;
        }
        self.rows = rows;
    }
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
    let keys: Vec<String> = { page.rows.iter() }
        .map(|row| format!("{row}#{}", page.moved.get(row).copied().unwrap_or(0)))
        .collect();
    let ids = page.rows.clone();
    let rows = col()
        .key("list")
        .growth(rune::GrowthSpec::default())
        .virtual_rows(
            ids.len(),
            sizes.pitch,
            move |_: &Gallery, at| keys[at].clone().into(),
            move |page: &Gallery, at| {
                let id = &ids[at];
                let words = page.words.get(id).cloned().unwrap_or_default();
                list::row(thread_row(page.paint(), id, &words, sizes))
            },
        );
    news::moves(
        col()
            .key("scroll")
            .grow(1.0)
            .min_h(0.0)
            .px(8.0)
            .pt(8.0)
            .scroll(rune::ScrollSpec {
                stick_bottom: false,
            })
            .child(el().key("top").h(0.0))
            .child(rows),
    )
}

/// The switches of the video, one above the other.
fn switches(page: &Gallery) -> El {
    let paint = page.paint();
    let rows = page.on.iter().map(|(name, on)| {
        rune::row()
            .gap(12.0)
            .h(18.0)
            .items_center()
            .child(switch::switch(paint, *on).label(name.clone()))
            .child(
                text(page.beside.get(name).cloned().unwrap_or_default())
                    .font(TextStyle::new(13.0, 400.0))
                    .color(paint.words)
                    .max_lines(1),
            )
    });
    col().padding(16.0).gap(12.0).children(rows)
}

fn view(page: &Gallery, _: &mut Cx<Gallery>) -> El {
    let shown = match page.shown {
        Shown::List => threads(page),
        Shown::Switches => switches(page),
    };
    let window = col()
        .w_full()
        .h_full()
        .fill(page.paint().ground)
        .child(shown);
    if page.moves {
        news::still(window)
    } else {
        window
    }
}

fn host(dark: bool, threads: Value, switches: Value) -> Host<Gallery> {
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
        ],
        ..AppSpec::new("parts", size, || unreachable!("the state is given"), view)
    };
    Host::new_with(spec, move || Gallery::new(dark, &threads, &switches))
}

/// Where each row is from the top of the list's box, and each knob from the left of its track.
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
    rows.chain(knobs).collect()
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

/// The scene is read now, so that this side and the web's cannot play different ones.
fn record(file: &Path, out: &Path, dark: bool) -> Result<(), Box<dyn Error>> {
    let scene: Value = serde_json::from_str(&std::fs::read_to_string(file)?)?;
    let (mut threads, mut switches) = (self::scene(THREADS), self::scene(SWITCH));
    let shown = match scene["name"].as_str() {
        Some("threads") => {
            threads = scene.clone();
            Shown::List
        }
        Some("switch") => {
            switches = scene.clone();
            Shown::Switches
        }
        name => return Err(format!("no video is called {name:?}: threads, switch").into()),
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
    let mut stepper = host(dark, threads, switches).headless_stepper(config)?;
    let mut before = scene.clone();
    let mut changes = Vec::new();
    for step in scene["steps"].as_array().into_iter().flatten() {
        let id = string(&step["id"]);
        let folder = out.join(&id);
        std::fs::create_dir_all(&folder)?;
        // The state before comes without a movement.
        stepper.update(|page, _| {
            page.shown = shown;
            if shown == Shown::List {
                page.rows = strings(&before["rows"]);
            } else {
                page.on = scene_switches(&before);
            }
            page.moves = false;
        });
        rest(&mut stepper)?;
        let mut frames = Vec::new();
        take(&mut stepper, &folder, &mut frames, -1000.0 / RATE)?;
        // As an answer of a server: nobody pressed.
        stepper.update(|page, tx| {
            if shown == Shown::List {
                page.change(strings(&step["rows"]), tx);
            } else {
                for ((_, on), next) in page
                    .on
                    .iter_mut()
                    .zip(step["on"].as_array().into_iter().flatten())
                {
                    *on = next.as_bool().unwrap_or_default();
                }
            }
        });
        before = step.clone();
        before["switches"] = scene["switches"].clone();
        for count in 0.. {
            let at = f64::from(count) * 1000.0 / RATE;
            if at > until + 0.01 {
                break;
            }
            // The first moment is the one of the change itself.
            stepper.step_by(if count == 0 { 0.0 } else { 1.0 / RATE })?;
            take(&mut stepper, &folder, &mut frames, at)?;
        }
        changes.push(json!({ "id": id, "what": step["what"], "frames": frames }));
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
        // Everything else is Rune's: a window, or its flags without one.
        _ => {
            host(false, scene(THREADS), scene(SWITCH)).run();
            return ExitCode::SUCCESS;
        }
    };
    match record(Path::new(file), Path::new(out), dark) {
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
