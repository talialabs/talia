//! A PowerPoint presentation: its slides as pictures, their words and the speaker's notes.
//!
//! Places are in points of the slide at its full size, counted from its top left corner. The engine
//! counts in the same: 96 to an inch.

use std::collections::HashSet;

use betteroffice_pptx::{
    CaretStop, PngTarget, PositionedTextLine, Presentation, Primitive, RenderOptions, Transform,
};

pub use crate::check::MAX_SLIDES;
use crate::{Picture, Refused, check, decoded, fonts};

/// English Metric Units, in which the file says how large a slide is.
const UNITS: f64 = 9_525.0;
/// No slide gives more text than this, in characters, nor in more lines.
const MAX_CHARS: usize = 200_000;
const MAX_LINES: usize = 20_000;
/// What is shown of the notes to one slide, in characters.
const MAX_NOTES: usize = 10_000;
/// And of the notes to all of them: the app lays them out, not the process that reads the file.
const MAX_ALL_NOTES: usize = 200_000;
/// Tables lie in tables no deeper than this.
const MAX_NESTED: usize = 32;

/// What there is about a slide besides its picture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Slide {
    /// It is left out when the presentation is given.
    pub is_hidden: bool,
    /// What the speaker has written down; empty without any.
    pub notes: String,
}

/// A line of a slide's text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// Ends with "\n" unless the next line goes on with it.
    pub text: String,
    /// Where each character begins, and where the last one ends.
    pub xs: Vec<f32>,
    pub top: f32,
    pub bottom: f32,
}

pub struct Deck {
    presentation: Presentation,
    size: [f32; 2],
    slides: Vec<Slide>,
}

impl Deck {
    /// # Errors
    /// When the file is no presentation, is locked, or is over a limit.
    pub fn open(bytes: &[u8]) -> Result<Self, Refused> {
        check::presentation(bytes)?;
        fonts::install();
        let presentation = Presentation::open(bytes).map_err(|_| Refused::Damaged)?;
        let deck = presentation.snapshot().map_err(|_| Refused::Damaged)?;
        if deck.slides.is_empty() || deck.slides.len() > MAX_SLIDES {
            return Err(Refused::NoSlides);
        }
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "the size of a slide"
        )]
        let points = |units: i64| (units as f64 / UNITS) as f32;
        let size = [points(deck.width_emu), points(deck.height_emu)];
        if !size.iter().all(|side| *side >= 1.0) {
            return Err(Refused::Damaged);
        }
        let hidden: HashSet<&str> = { presentation.slides().iter() }
            .filter(|slide| slide.hidden == Some(true))
            .map(|slide| slide.part_path.as_str())
            .collect();
        let mut left = MAX_ALL_NOTES;
        let slides = { deck.slides.iter() }
            .map(|slide| {
                let notes = shortened(slide.notes.trim(), left.min(MAX_NOTES));
                left = left.saturating_sub(notes.chars().count());
                Slide {
                    is_hidden: { slide.source_part_path.as_deref() }
                        .is_some_and(|path| hidden.contains(path)),
                    notes,
                }
            })
            .collect();
        Ok(Self {
            presentation,
            size,
            slides,
        })
    }

    #[must_use]
    pub fn slides(&self) -> &[Slide] {
        &self.slides
    }

    /// The width and height that every slide has.
    #[must_use]
    pub fn size(&self) -> [f32; 2] {
        self.size
    }

    /// A slide, `scale` pixels to a point; fewer when that is too much for the engine. None when it
    /// cannot be drawn.
    #[must_use]
    pub fn draw(&self, slide: usize, scale: f32) -> Option<Picture> {
        let tries = [scale, scale.min(1.0), scale.min(0.5)];
        tries.into_iter().find_map(|scale| {
            let options = RenderOptions {
                scale,
                ..RenderOptions::default()
            };
            let target = PngTarget { slide };
            let drawn = self.presentation.render_png(target, &options).ok()?;
            let (rgba, line, [width, height]) = decoded(&drawn.bytes)?;
            (line == width * 4).then_some(Picture {
                width: u32::try_from(width).ok()?,
                height: u32::try_from(height).ok()?,
                rgba,
            })
        })
    }

    /// The text of a slide in the order it is drawn. None when it cannot be laid out.
    #[must_use]
    pub fn lines(&self, slide: usize) -> Option<Vec<Line>> {
        let drawn = self.presentation.render_slide(slide).ok()?;
        let mut lines = Vec::new();
        read(&drawn.display_list.primitives, &[], &mut lines);
        Some(lines)
    }
}

/// The notes as far as they are shown.
fn shortened(notes: &str, most: usize) -> String {
    match notes.char_indices().nth(most) {
        Some((end, _)) => format!("{}\u{2026}", &notes[..end]),
        None => notes.to_owned(),
    }
}

/// A box, and how it is turned about its middle.
type Frame = ([f32; 4], Transform);

/// Where a point of a turned box is seen.
fn turned(([x, y, width, height], by): &Frame, [px, py]: [f32; 2]) -> [f32; 2] {
    let middle = [x + width / 2.0, y + height / 2.0];
    let (sin, cos) = by.rotation_deg.to_radians().sin_cos();
    let across = (px - middle[0]) * if by.flip_h { -1.0 } else { 1.0 };
    let down = (py - middle[1]) * if by.flip_v { -1.0 } else { 1.0 };
    [
        middle[0] + across * cos - down * sin,
        middle[1] + across * sin + down * cos,
    ]
}

/// Takes the text of what is drawn, also of tables and charts; `frames` are those around it.
fn read(drawn: &[Primitive], frames: &[Frame], into: &mut Vec<Line>) {
    for one in drawn {
        match one {
            Primitive::TextBox {
                x,
                y,
                w,
                h,
                lines,
                transform,
                ..
            } => {
                let mut frames = frames.to_vec();
                frames.push(([*x, *y, *w, *h], *transform));
                frames.retain(|(_, by)| !by.is_identity());
                for (index, line) in lines.iter().enumerate() {
                    // A paragraph's end is a place of its own.
                    let goes_on =
                        { lines.get(index + 1) }.is_some_and(|next| next.start == line.end);
                    if !push(line, goes_on, &frames, into) {
                        return;
                    }
                }
            }
            Primitive::Chart {
                x,
                y,
                w,
                h,
                primitives,
                transform,
                ..
            }
            | Primitive::Table {
                x,
                y,
                w,
                h,
                primitives,
                transform,
                ..
            } if frames.len() < MAX_NESTED => {
                let mut frames = frames.to_vec();
                frames.push(([*x, *y, *w, *h], *transform));
                read(primitives, &frames, into);
            }
            _ => {}
        }
    }
}

/// Where the caret stands before a character, by its place in the text.
fn stop(stops: &[CaretStop], at: u32) -> Option<f32> {
    let found = stops.iter().find(|stop| stop.position == at)?;
    Some(found.x)
}

/// False when there is no more room.
fn push(line: &PositionedTextLine, goes_on: bool, frames: &[Frame], into: &mut Vec<Line>) -> bool {
    let before: usize = into.iter().map(|line| line.xs.len()).sum();
    if into.len() >= MAX_LINES || before >= MAX_CHARS {
        return false;
    }
    let mut text = String::new();
    let mut xs = Vec::new();
    let mut end = line.x;
    for run in &line.runs {
        let units: usize = run.text.chars().map(char::len_utf16).sum();
        let is_placed = run.end.saturating_sub(run.start) as usize == units;
        let mut at = run.start;
        let mut done = 0.0;
        #[expect(clippy::cast_precision_loss, reason = "the characters of a line")]
        let share = run.width / run.text.chars().count().max(1) as f32;
        for character in run.text.chars() {
            // The sign before a paragraph has no place in the text, nor has a part of a character
            // that is put together.
            let place = is_placed.then(|| stop(&line.caret_stops, at)).flatten();
            xs.push(place.unwrap_or(run.x + done));
            text.push(if character.is_control() {
                ' '
            } else {
                character
            });
            done += share;
            at = at.saturating_add(u32::try_from(character.len_utf16()).unwrap_or(1));
        }
        let place = is_placed.then(|| stop(&line.caret_stops, at)).flatten();
        end = place.unwrap_or(run.x + run.width);
    }
    if text.is_empty() {
        return true;
    }
    xs.push(end);
    let (mut top, mut bottom) = (line.y, line.y + line.height);
    if !frames.is_empty() {
        // A turned line is taken as the box around it.
        let (left, right) = (line.x, line.x + line.width);
        let corners = [[left, top], [right, top], [left, bottom], [right, bottom]];
        let corners = corners.map(|corner| {
            { frames.iter().rev() }.fold(corner, |corner, frame| turned(frame, corner))
        });
        let least = |side: usize| corners.iter().map(|at| at[side]).fold(f32::MAX, f32::min);
        let most = |side: usize| corners.iter().map(|at| at[side]).fold(f32::MIN, f32::max);
        (top, bottom) = (least(1), most(1));
        let (left, wide) = (least(0), most(0) - least(0));
        #[expect(clippy::cast_precision_loss, reason = "the characters of a line")]
        let share = wide / (xs.len() - 1) as f32;
        for (index, x) in xs.iter_mut().enumerate() {
            #[expect(clippy::cast_precision_loss, reason = "the characters of a line")]
            let index = index as f32;
            *x = left + share * index;
        }
    }
    if !{ xs.iter().chain([&top, &bottom]) }.all(|place| place.is_finite()) {
        return true;
    }
    if !goes_on {
        text.push('\n');
    }
    into.push(Line {
        text,
        xs,
        top,
        bottom,
    });
    true
}
