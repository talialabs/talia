//! A font of the File tab: its file, and a sample drawn with it. The font stays in the drawing:
//! it is not one of the app's, so it cannot stand in for one of the same name.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};

use rune::{Pixels, SvgRasterOptions, svg_rgba_with_options};
use rune_text_fonts::fonts::woff2;
use serde_json::json;
use talia_native_client::Call;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools::font::{self, Refused};

use super::Key;
use crate::app::Main;

/// The size of the sample in points; it is drawn at twice that.
pub(crate) const SAMPLE: (f32, f32) = (560.0, 200.0);
const DRAWN_FROM: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="560" height="200">
<rect width="560" height="200" rx="8" fill="#ffffff"/>
<g fill="#18181b">
<text x="24" y="60" font-size="36">Font preview</text>
<text x="24" y="118" font-size="30">The quick brown fox jumps</text>
<text x="24" y="160" font-size="30">over the lazy dog.</text>
</g></svg>"##;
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

/// The sample in the font that the file `bytes` holds.
fn drawn(bytes: Vec<u8>) -> Result<Pixels, Refused> {
    let mut font = font::sfnt(bytes)?;
    if woff2::is_woff2(&font) {
        font = woff2::decode_woff2_with_limit(&font, 3 * font::MAX_BYTES)
            .map_err(|_| Refused::Damaged)?;
    }
    let font = font::without_names(font)?;
    let options = SvgRasterOptions::new(0).font_bytes(font);
    // A font is a stranger's data: a drawer that gives up on it must not leave "Loading".
    let drawn = catch_unwind(AssertUnwindSafe(|| {
        svg_rgba_with_options(DRAWN_FROM.as_bytes(), &options)
    }));
    match drawn {
        Ok(Ok((width, height, rgba))) => Ok(Pixels::from_rgba(width, height, rgba)),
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
