//! Every part in every state it can be in, one picture each, and each change between two states at
//! its start, its middle and its end. `tools/parts-video/pictures.mjs` compares them with the
//! approved ones; `parts-gallery --scene piece` is not needed, the pictures are the gallery.

use std::error::Error;
use std::path::Path;
use std::rc::Rc;

use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{El, ElementInfo, Tx, col};
use serde_json::{Value, json};

use super::{Gallery, MESSAGES, RATE, SCALE, SWITCH, Shown, THREADS, asked, host};

pub mod badge;
pub mod button;
mod checkbox;
mod choice_card;
mod choices;
mod dialog;
mod empty;
mod fold;
mod group;
pub mod line;
mod link;
mod list;
mod menu;
mod message;
mod offer;
mod searched;
mod steps;
mod surface;
mod switch;

/// The pictures of each part. A new part is a file of its own and its line here and above.
const PARTS: &[fn(&mut Vec<Story>)] = &[
    badge::stories,
    button::stories,
    checkbox::stories,
    choice_card::stories,
    choices::stories,
    dialog::stories,
    empty::stories,
    fold::stories,
    group::stories,
    line::stories,
    link::stories,
    list::stories,
    menu::stories,
    message::stories,
    offer::stories,
    searched::stories,
    steps::stories,
    surface::stories,
    switch::stories,
];

/// The name of what the pointer and the keyboard go to.
const PIECE: &str = "piece";

/// A part in one of its states, as it stands in a picture.
pub trait Part: Copy + 'static {
    /// All that is in the window. A part that needs no more room than its own is put `alone`.
    fn draw(self, page: &Gallery) -> El;
}

/// What draws the part that is seen.
pub type Drawn = Rc<dyn Fn(&Gallery) -> El>;

impl Gallery {
    pub fn show(&mut self, part: impl Part) {
        self.shown = Shown::Piece;
        self.piece = Some(Rc::new(move |page: &Gallery| part.draw(page)));
    }
}

pub fn view(page: &Gallery) -> Option<El> {
    page.piece.as_ref().map(|draw| draw(page))
}

fn alone(part: El) -> El {
    col().padding(8.0).items_start().child(part)
}

/// Where the pointer and the keyboard are when the picture is taken.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Rest,
    Pointer,
    Pressed,
    Keys,
}

type News = dyn Fn(&mut Gallery, &mut Tx);

/// What brings a change about.
enum Act {
    /// News of a server, or a timer: nobody did anything.
    Told(Box<News>),
    PointerComes,
    PointerGoes,
    /// The button goes down on the part and stays there.
    Press,
    /// It was down, and is let go.
    Release,
}

enum Then {
    Still(Look),
    /// Taken at once, after `middle` milliseconds and at rest.
    Moves {
        act: Act,
        middle: f64,
    },
}

/// What brings the window to where the picture begins.
type Setup = Box<dyn Fn(&mut Gallery)>;

struct Story {
    name: String,
    width: f32,
    height: f32,
    setup: Setup,
    /// Something in it turns for as long as it is seen, and asks for its frames.
    turns: bool,
    then: Then,
}

fn story(
    name: impl Into<String>,
    (width, height): (f32, f32),
    setup: impl Fn(&mut Gallery) + 'static,
    then: Then,
) -> Story {
    Story {
        name: name.into(),
        width,
        height,
        setup: Box::new(setup),
        turns: false,
        then,
    }
}

fn piece(part: impl Part) -> impl Fn(&mut Gallery) + 'static {
    move |page| page.show(part)
}

fn told(change: impl Fn(&mut Gallery, &mut Tx) + 'static) -> Act {
    Act::Told(Box::new(change))
}

fn turn(to: impl Part) -> Act {
    told(move |page, _| page.show(to))
}

fn moves(act: Act, middle: f64) -> Then {
    Then::Moves { act, middle }
}

const LOOKS: [(&str, Look); 4] = [
    ("rest", Look::Rest),
    ("pointer", Look::Pointer),
    ("pressed", Look::Pressed),
    ("keys", Look::Keys),
];

/// A second in few steps: each draws the window, which nobody looks at.
fn settle(stepper: &mut HeadlessStepper<Gallery>) -> Result<(), Box<dyn Error>> {
    for _ in 0..20 {
        stepper.step_by(0.05)?;
    }
    Ok(())
}

/// Whether the pointer and the keyboard go to it. A step says after its name which one it is.
fn is_piece(one: &ElementInfo) -> bool {
    let after = one
        .label
        .as_deref()
        .and_then(|name| name.strip_prefix(PIECE));
    after.is_some_and(|more| more.is_empty() || more.starts_with(", step "))
}

/// Where the middle of the part is.
fn middle_of(stepper: &HeadlessStepper<Gallery>) -> Result<(f32, f32), Box<dyn Error>> {
    let all = stepper.runtime().elements();
    let part = all
        .iter()
        .find(|one| is_piece(one))
        .ok_or("no part to point at")?;
    let [x, y, wide, high] = part.rect;
    // Towards the start of a line, where no button of its own is.
    Ok((x + (wide / 2.0).min(24.0), y + high / 2.0))
}

/// Takes the pointer or the keyboard where the look wants it.
fn attend(stepper: &mut HeadlessStepper<Gallery>, look: Look) -> Result<(), Box<dyn Error>> {
    if look == Look::Rest {
        return Ok(());
    }
    if look == Look::Keys {
        let (role, name) = stepper
            .runtime()
            .elements()
            .iter()
            .find(|one| is_piece(one))
            .map(|one| (one.role.to_string(), one.label.clone().unwrap_or_default()))
            .ok_or("no part to go to")?;
        // Nothing to go to where the part is switched off: its picture stays that of rest.
        let _ = stepper.runtime_mut().try_focus_by_role(&role, &name);
        return Ok(());
    }
    let (x, y) = middle_of(stepper)?;
    stepper.runtime_mut().pointer_move(x, y);
    if look == Look::Pressed {
        settle(stepper)?;
        stepper.runtime_mut().pointer_down(x, y);
    }
    Ok(())
}

fn act(stepper: &mut HeadlessStepper<Gallery>, act: &Act) -> Result<(), Box<dyn Error>> {
    match act {
        Act::Told(change) => stepper.update(|page, tx| change(page, tx)),
        Act::PointerGoes => stepper.runtime_mut().pointer_leave(),
        Act::PointerComes | Act::Press | Act::Release => {
            let (x, y) = middle_of(stepper)?;
            let runtime = stepper.runtime_mut();
            match act {
                Act::Press => runtime.pointer_down(x, y),
                Act::Release => runtime.pointer_up(x, y),
                _ => runtime.pointer_move(x, y),
            }
        }
    }
    Ok(())
}

/// The picture of this moment, named for its moment and theme.
fn take(
    stepper: &mut HeadlessStepper<Gallery>,
    out: &Path,
    name: &str,
) -> Result<(), Box<dyn Error>> {
    let picture = stepper.read_rgba_buffer()?;
    let file = format!("{name}-{}x{}.rgba", picture.width, picture.height);
    std::fs::write(out.join(file), &picture.bytes)?;
    Ok(())
}

fn draw(story: &Story, dark: bool, out: &Path) -> Result<Vec<Value>, Box<dyn Error>> {
    let theme = if dark { "dark" } else { "light" };
    let size = (story.width, story.height);
    let config = HeadlessStepperConfig {
        size: Some(size),
        scale: SCALE,
        fps: RATE,
        dark,
        ..HeadlessStepperConfig::default()
    };
    let scenes = (
        super::scene(THREADS),
        super::scene(SWITCH),
        super::scene(MESSAGES),
    );
    let mut stepper = host(dark, scenes.0, scenes.1, scenes.2).headless_stepper(config)?;
    stepper.update(|page, _| (story.setup)(page));
    settle(&mut stepper)?;
    let mut names = Vec::new();
    let name = &story.name;
    match &story.then {
        Then::Still(look) => {
            attend(&mut stepper, *look)?;
            settle(&mut stepper)?;
            let called = format!("{name}.{theme}");
            take(&mut stepper, out, &called)?;
            names.push(called);
        }
        Then::Moves { act: what, middle } => {
            // What goes has to be there first.
            match what {
                Act::PointerGoes => attend(&mut stepper, Look::Pointer)?,
                Act::Release => attend(&mut stepper, Look::Pressed)?,
                Act::Press => attend(&mut stepper, Look::Pointer)?,
                Act::Told(_) | Act::PointerComes => {}
            }
            settle(&mut stepper)?;
            act(&mut stepper, what)?;
            stepper.step_by(0.0)?;
            let start = format!("{name}.start.{theme}");
            take(&mut stepper, out, &start)?;
            let mut at = 0.0;
            while at + 0.01 < *middle {
                stepper.step_by(1.0 / RATE)?;
                at += 1000.0 / RATE;
            }
            let half = format!("{name}.middle.{theme}");
            take(&mut stepper, out, &half)?;
            settle(&mut stepper)?;
            let end = format!("{name}.end.{theme}");
            take(&mut stepper, out, &end)?;
            names.extend([start, half, end]);
        }
    }
    let asked = asked(&mut stepper);
    Ok(names
        .into_iter()
        .map(|picture| json!({ "picture": picture, "width": story.width, "height": story.height, "asked": asked, "turns": story.turns }))
        .collect())
}

/// Every picture into `out`, and `states.json` with what was asked for at rest.
pub fn record(out: &Path, only: &str) -> Result<(), Box<dyn Error>> {
    let mut stories = Vec::new();
    for add in PARTS {
        add(&mut stories);
    }
    std::fs::create_dir_all(out)?;
    let mut all = Vec::new();
    for story in stories.iter().filter(|one| one.name.starts_with(only)) {
        for dark in [false, true] {
            all.extend(draw(story, dark, out)?);
        }
    }
    if all.is_empty() {
        return Err(format!("no part's name begins with {only:?}").into());
    }
    std::fs::write(out.join("states.json"), Value::from(all).to_string())?;
    Ok(())
}
