//! The other side of the file view's PDF: `talia-native --pdf-worker`. A PDF is a file anyone may
//! have made, so it is read in a process of its own, which the app kills when it takes too long
//! and may lose to a crash. It gets the file and the password on its standard input, answers on
//! its standard output, and ends when its input does.

use std::io::{self, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, mpsc};

use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use hayro::hayro_syntax::page::Page;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::kurbo::{Affine, BezPath, Point, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};

use super::wire::{Ask, Run, Said};
use talia_native_client::pdf::MAX_PAGES;

/// No page is drawn with more pixels than this, whatever its size and the zoom.
const MAX_PIXELS: f32 = 8_000_000.0;
/// Nor with a longer side.
const MAX_SIDE: f32 = 8_192.0;
/// No page gives more text than this, in characters.
const MAX_CHARS: usize = 200_000;
/// Nor in more pieces, so that what says where they are stays well under a head's limit.
const MAX_RUNS: usize = 20_000;
/// The most address space the worker may have: a file can say its pictures are any size, and can
/// unpack to any length. A worker that asks for more ends, and only it.
#[cfg(all(unix, not(target_os = "openbsd")))]
const MOST_MEMORY: u64 = 2 * 1024 * 1024 * 1024;

/// Takes from this process what a file could use up. What a system refuses it goes without.
#[cfg(all(unix, not(target_os = "openbsd")))]
fn limit_memory() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

    let had = getrlimit(Resource::As);
    let most = [had.current, had.maximum]
        .into_iter()
        .flatten()
        .fold(MOST_MEMORY, u64::min);
    let most = Rlimit {
        current: Some(most),
        maximum: Some(most),
    };
    let _ = setrlimit(Resource::As, most);
    // When the machine is short of memory all the same, this is the process to end.
    #[cfg(target_os = "linux")]
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
}

#[cfg(not(all(unix, not(target_os = "openbsd"))))]
fn limit_memory() {}

/// Answers until the input ends, and then ends the process: also in the middle of a page.
pub fn run() -> std::process::ExitCode {
    limit_memory();
    let (asks, asked) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(ask) = Ask::receive(&mut input) {
            if asks.send(ask).is_err() {
                break;
            }
        }
        std::process::exit(0);
    });
    // What a panic says could hold some of the file.
    std::panic::set_hook(Box::new(|_| {}));
    let mut output = io::stdout().lock();
    match serve(&asked, &mut output) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

/// Opens the file, asking again for as long as the password is not right, then draws and reads.
fn serve(asked: &mpsc::Receiver<Ask>, to: &mut impl Write) -> io::Result<()> {
    let mut file = Arc::default();
    let pdf = loop {
        let Ok(Ask::Open { password, bytes }) = asked.recv() else {
            return Ok(());
        };
        if !bytes.is_empty() {
            file = bytes;
        }
        match open(Arc::clone(&file), &password) {
            Ok(pdf) => break pdf,
            Err(said) => said.send(to)?,
        }
    };
    let pages = pdf.pages();
    Said::Pages {
        sizes: (pages.iter().take(MAX_PAGES))
            .map(Page::render_dimensions)
            .collect(),
        total: pages.len(),
    }
    .send(to)?;
    let cache = RenderCache::new();
    let read = InterpreterCache::new();
    while let Ok(ask) = asked.recv() {
        let (page, of_text, said) = match ask {
            Ask::Draw { page, scale } => (
                page,
                false,
                pages.get(page).and_then(|shown| {
                    catch_unwind(AssertUnwindSafe(|| draw(shown, &cache, page, scale))).ok()
                }),
            ),
            Ask::Text { page } => (
                page,
                true,
                pages.get(page).and_then(|shown| {
                    let text = catch_unwind(AssertUnwindSafe(|| text(shown, &read)));
                    text.ok().map(|runs| Said::Text { page, runs })
                }),
            ),
            Ask::Open { .. } => return Ok(()),
        };
        let failed = Said::Failed {
            page,
            text: of_text,
        };
        said.unwrap_or(failed).send(to)?;
    }
    Ok(())
}

/// The document, or what to say instead.
pub(crate) fn open(bytes: Arc<Vec<u8>>, password: &str) -> Result<Pdf, Said> {
    let opened = catch_unwind(AssertUnwindSafe(|| {
        let pdf = Pdf::new_with_password(bytes, password)?;
        // A document without a page is no document to show.
        let empty = pdf.pages().is_empty();
        Ok::<_, LoadPdfError>((!empty).then_some(pdf))
    }));
    match opened {
        Ok(Ok(Some(pdf))) => Ok(pdf),
        Ok(Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected))) => Err(Said::Locked),
        _ => Err(Said::Broken),
    }
}

/// The scale a page is drawn with when `wanted` would be more than the limits.
#[must_use]
pub fn bounded(width: f32, height: f32, wanted: f32) -> f32 {
    let (width, height) = (width.max(1.0), height.max(1.0));
    let pixels = (MAX_PIXELS / (width * height)).sqrt();
    let side = MAX_SIDE / width.max(height);
    wanted.min(pixels).min(side).max(0.001)
}

pub(crate) fn draw<'a>(
    page: &'a Page<'a>,
    cache: &RenderCache<'a>,
    number: usize,
    wanted: f32,
) -> Said {
    let (width, height) = page.render_dimensions();
    let scale = bounded(width, height, wanted);
    if width * scale < 1.0 || height * scale < 1.0 {
        return Said::Failed {
            page: number,
            text: false,
        };
    }
    let map = render(
        page,
        cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    Said::Drawn {
        page: number,
        scale: wanted,
        width: u32::from(map.width()),
        height: u32::from(map.height()),
        // On white, the premultiplied colours are the colours.
        rgba: map.data_as_u8_slice().to_vec(),
    }
}

/// The text of a page, a line or a part of one at a time, in the order the page draws it.
pub(crate) fn text<'a>(page: &'a Page<'a>, cache: &InterpreterCache<'a>) -> Vec<Run> {
    let (width, height) = page.render_dimensions();
    let transform = Affine::new(page.initial_transform(true).as_coeffs());
    let mut context = Context::new(
        transform,
        Rect::new(0.0, 0.0, f64::from(width), f64::from(height)),
        cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut read = Read::default();
    interpret_page(page, &mut context, &mut read);
    read.finish()
}

/// One character, where its line begins and ends on it, in points.
struct Placed {
    start: Point,
    end: Point,
    /// The height of the font there.
    size: f64,
}

/// Collects the text while a page is gone through; nothing is drawn.
#[derive(Default)]
struct Read {
    runs: Vec<Run>,
    chars: usize,
    /// Where the last character was, to tell the next word and line.
    last: Option<Placed>,
}

impl Read {
    fn push(&mut self, said: &str, at: &Placed) {
        // A glyph that says nothing is no piece of the text.
        if self.chars >= MAX_CHARS || said.is_empty() {
            return;
        }
        let mut gap = false;
        let mut broke = true;
        if let Some(last) = &self.last {
            let size = last.size.max(1.0);
            // Painted twice in the same place, to fill and to outline or to seem bold.
            if (at.start - last.start).hypot() < size * 0.05 {
                return;
            }
            let along = last.end - last.start;
            let along = if along.hypot() > 0.001 {
                along / along.hypot()
            } else {
                hayro::kurbo::Vec2::new(1.0, 0.0)
            };
            let moved = at.start - last.end;
            let forward = moved.dot(along);
            let across = moved.cross(along).abs();
            broke = across > size * 0.5 || forward < -size * 1.5;
            gap = !broke && forward > size * 0.2;
        }
        let top = narrow(at.start.y - at.size * 0.8);
        let bottom = narrow(at.start.y + at.size * 0.2);
        let (from, to) = (narrow(at.start.x), narrow(at.end.x));
        if broke && self.runs.len() >= MAX_RUNS {
            self.chars = MAX_CHARS;
            return;
        }
        if broke {
            if let Some(run) = self.runs.last_mut() {
                run.text.push('\n');
            }
            self.runs.push(Run {
                text: String::new(),
                xs: vec![from],
                top,
                bottom,
            });
        }
        let Some(run) = self.runs.last_mut() else {
            return;
        };
        let spaced = |c: Option<char>| c.is_some_and(char::is_whitespace);
        if gap && !spaced(run.text.chars().next_back()) && !spaced(said.chars().next()) {
            run.text.push(' ');
            run.xs.push(from);
            self.chars += 1;
        }
        // A ligature is several characters on one glyph.
        let room = MAX_CHARS.saturating_sub(self.chars);
        #[expect(clippy::cast_precision_loss, reason = "characters of a glyph")]
        let count = said.chars().take(room).count() as f32;
        let mut x = from;
        if let Some(end) = run.xs.last_mut() {
            // The line goes on where this character begins.
            *end = from;
        }
        for c in said.chars().take(room) {
            run.text.push(c);
            x += (to - from) / count;
            run.xs.push(x);
            self.chars += 1;
        }
        run.top = run.top.min(top);
        run.bottom = run.bottom.max(bottom);
        self.last = Some(Placed {
            start: at.start,
            end: at.end,
            size: at.size,
        });
    }

    fn finish(mut self) -> Vec<Run> {
        if let Some(run) = self.runs.last_mut() {
            run.text.push('\n');
        }
        self.runs
    }
}

fn narrow(value: f64) -> f32 {
    #[expect(clippy::cast_possible_truncation, reason = "places on a page")]
    let value = value as f32;
    value
}

impl<'a> Device<'a> for Read {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'a>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for glyph in run.glyphs() {
            let said = match glyph.as_unicode() {
                Some(BfString::Char(c)) => c.to_string(),
                Some(BfString::String(said)) => said,
                None => continue,
            };
            let place = props.transform * glyph.transform();
            let advance = match &**glyph {
                Glyph::Outline(glyph) => glyph.advance_width(),
                Glyph::Type3(glyph) => glyph.advance_width(),
            };
            // In the units of a glyph, of which the font is a thousand high.
            let advance = f64::from(advance.unwrap_or(500.0));
            let start = place * Point::ZERO;
            let size = (place * Point::new(0.0, 1000.0) - start).hypot();
            let end = place * Point::new(advance, 0.0);
            if !(start.x.is_finite() && start.y.is_finite() && end.x.is_finite()) {
                continue;
            }
            self.push(&said, &Placed { start, end, size });
        }
    }

    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}
