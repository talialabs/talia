//! A font of the File tab: its file, and a sample drawn with it. The font stays in the drawing:
//! it is not one of the app's, so it cannot stand in for one of the same name.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};

use rune::{Pixels, SvgRasterOptions, svg_rgba_with_options};
use rune_font::{
    F2Dot14, FontRef, GlyphScratch, OutlineSink, ShapeBuffer, ShapePlan, guess_script_direction,
    tags,
};
use rune_text_fonts::fonts::woff2;
use serde_json::json;
use talia_native_client::Call;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools::font::{self, Refused};

use super::Key;
use crate::app::Main;

/// The size of the sample in points; it is drawn at twice that.
pub(crate) const SAMPLE: (f32, f32) = (560.0, 200.0);
/// The lines of the sample, each with how far down and how large it is.
const LINES: [(&str, u32, u32); 3] = [
    ("Font preview", 60, 36),
    ("The quick brown fox jumps", 118, 30),
    ("over the lazy dog.", 160, 30),
];
/// The most pieces of outline that the sample may be made of. A real font needs a few thousand;
/// a hostile one of a few KB can ask for thousands of millions, which the drawer would all keep.
const MAX_PIECES: usize = 500_000;
const UNREAD: &str = "The font could not be loaded.";

type Sample = Arc<OnceLock<Result<Pixels, Refused>>>;

enum Got {
    Loading,
    /// Empty while it is drawn.
    Read(Sample),
    Failed,
}

struct Held {
    number: u64,
    got: Got,
    /// The window is to be drawn again once the sample is.
    waiting: bool,
}

impl Held {
    fn ready(&self) -> bool {
        !matches!(&self.got, Got::Read(sample) if sample.get().is_none())
    }
}

/// What the view draws.
pub(crate) enum Shown<'a> {
    Loading,
    /// Why it is not shown, and whether it can be asked for again.
    Not(String, bool),
    Sample(&'a Pixels),
}

#[derive(Default)]
pub(super) struct State {
    held: HashMap<Key, Held>,
    asked: u64,
}

impl State {
    pub(super) fn keys(&self) -> impl Iterator<Item = &Key> {
        self.held.keys()
    }

    /// Lets go of the fonts that `shown` does not name.
    pub(super) fn keep(&mut self, shown: impl Fn(&Key) -> bool) {
        self.held.retain(|key, _| shown(key));
    }

    /// True when a sample was drawn since this was last asked.
    pub(super) fn arrived(&mut self) -> bool {
        let mut any = false;
        for held in self.held.values_mut() {
            if held.waiting && held.ready() {
                held.waiting = false;
                any = true;
            }
        }
        any
    }
}

fn picture_of_the_lines() -> String {
    let mut svg = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="560" height="200">
<rect width="560" height="200" rx="8" fill="#ffffff"/>
<g fill="#18181b">"##,
    );
    for (words, down, size) in LINES {
        let line = format!(r#"<text x="24" y="{down}" font-size="{size}">{words}</text>"#);
        svg.push_str(&line);
    }
    svg.push_str("</g></svg>");
    svg
}

/// Counts the pieces of outlines and keeps none of them.
struct Pieces(usize);

impl OutlineSink for Pieces {
    fn move_to(&mut self, _: f32, _: f32) {
        self.0 += 1;
    }

    fn line_to(&mut self, _: f32, _: f32) {
        self.0 += 1;
    }

    fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
        self.0 += 1;
    }

    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
        self.0 += 1;
    }

    fn close(&mut self) {
        self.0 += 1;
    }
}

/// Whether the sample in `font` stays within [`MAX_PIECES`]. The lines are shaped and outlined
/// as the drawer does it (`shape_run_to_path` of `rune-svg`), one glyph at a time, so that no
/// more than one glyph is ever held. A font that cannot be read here is left to the drawer,
/// which then draws nothing of it either.
fn affordable(font: &[u8]) -> bool {
    let Ok(font) = FontRef::from_index(font, 0) else {
        return true;
    };
    let mut coords = Vec::new();
    if font
        .normalize_coords(&[(tags::WGHT, 400.0)], &mut coords)
        .is_err()
        || coords.iter().all(|one| *one == F2Dot14::ZERO)
    {
        coords.clear();
    }
    let mut shaped = ShapeBuffer::new();
    let mut glyph = GlyphScratch::default();
    let mut pieces = Pieces(0);
    for (words, ..) in LINES {
        let (script, direction) = guess_script_direction(words);
        let Ok(plan) = ShapePlan::new(&font, script, None, direction, &[], &coords) else {
            return true;
        };
        if plan
            .shape_scaled(&font, words, &coords, 1.0, &mut shaped)
            .is_err()
        {
            continue;
        }
        for one in shaped.glyphs() {
            let sink = &mut pieces;
            let _ = font.outline_glyph_scaled(one.gid, &coords, 1.0, &mut glyph, sink);
            if pieces.0 > MAX_PIECES {
                return false;
            }
        }
    }
    true
}

/// The sample in the font that the file `bytes` holds.
fn drawn(bytes: Vec<u8>) -> Result<Pixels, Refused> {
    let mut font = font::sfnt(bytes)?;
    if woff2::is_woff2(&font) {
        font = woff2::decode_woff2_with_limit(&font, 3 * font::MAX_BYTES)
            .map_err(|_| Refused::Damaged)?;
    }
    let font = font::without_names(font)?;
    // A font is a stranger's data: a drawer that gives up on it must not leave "Loading".
    let drawn = catch_unwind(AssertUnwindSafe(|| {
        if !affordable(&font) {
            return None;
        }
        let options = SvgRasterOptions::new(0).font_bytes(font);
        Some(svg_rgba_with_options(
            picture_of_the_lines().as_bytes(),
            &options,
        ))
    }));
    match drawn {
        Ok(Some(Ok((width, height, rgba)))) => Ok(Pixels::from_rgba(width, height, rgba)),
        _ => Err(Refused::Damaged),
    }
}

impl Main {
    /// Reads the font that is shown, as far as it is not here.
    pub(super) fn follow_font(&mut self, key: &Key, changed: bool) {
        // Read again each time it is shown, and on Refresh: it may have changed since.
        if changed || !self.file_tools.fonts.held.contains_key(key) {
            self.get_font(key.clone());
        }
    }

    fn get_font(&mut self, key: Key) {
        let fonts = &mut self.file_tools.fonts;
        fonts.asked += 1;
        let number = fonts.asked;
        let held = Held {
            number,
            got: Got::Loading,
            waiting: false,
        };
        fonts.held.insert(key.clone(), held);
        let resource = json!({"_tag": "draft-workspace-file", "cwd": key.0, "path": key.1,
            "disposition": "attachment"});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let address = answer
                .as_ref()
                .ok()
                .and_then(|value| attached::address(value).map(str::to_owned));
            let Some(address) = address else {
                main.keep_font(&key, number, Got::Failed);
                return;
            };
            main.get_file(
                Source::Path(address),
                |_| None,
                move |main, file| match file {
                    Ok(file) => main.draw_font(&key, number, file.bytes.to_vec()),
                    // An answer longer than the app reads is told as one that did not arrive.
                    Err(refusal) if refusal.text.contains("length limit") => {
                        let large = Sample::default();
                        let _ = large.set(Err(Refused::TooLarge));
                        main.keep_font(&key, number, Got::Read(large));
                    }
                    Err(_) => main.keep_font(&key, number, Got::Failed),
                },
            );
        });
    }

    fn draw_font(&mut self, key: &Key, number: u64, bytes: Vec<u8>) {
        let sample = Sample::default();
        let into = Arc::clone(&sample);
        match self.file_tools.waker.clone() {
            Some(waker) => {
                std::thread::spawn(move || {
                    let _ = into.set(drawn(bytes));
                    waker();
                });
            }
            None => {
                let _ = into.set(drawn(bytes));
            }
        }
        self.keep_font(key, number, Got::Read(sample));
    }

    fn keep_font(&mut self, key: &Key, number: u64, got: Got) {
        let held = self.file_tools.fonts.held.get_mut(key);
        if let Some(held) = held.filter(|held| held.number == number) {
            held.got = got;
            held.waiting = !held.ready();
        }
    }

    pub(crate) fn font_shown(&self, path: &str) -> Shown<'_> {
        let held = self
            .key_of(path)
            .and_then(|key| self.file_tools.fonts.held.get(&key));
        match held.map(|held| &held.got) {
            None | Some(Got::Loading) => Shown::Loading,
            Some(Got::Failed) => Shown::Not(UNREAD.to_owned(), true),
            Some(Got::Read(sample)) => match sample.get() {
                None => Shown::Loading,
                Some(Ok(pixels)) => Shown::Sample(pixels),
                Some(Err(refused)) => Shown::Not(refused.to_string(), false),
            },
        }
    }

    /// Reads it anew, after it could not be loaded.
    pub(crate) fn font_again(&mut self, path: &str) {
        if let Some(key) = self.key_of(path) {
            self.get_font(key);
        }
    }
}
