//! Pages from files into pictures, with the time each step takes, to compare them with a
//! browser's. One line per page on standard input:
//! `<html file> <width> <dark|light> <scale> <png file>`; one JSON line back for each. After the
//! file may stand what a person then does, and there is a picture after each (`<png file>.1.png`):
//! `move:x,y`, `click:x,y`, `down:x,y`, `drag:x,y`, `up:x,y`, `wheel:x,y,down`, `key:name`.
//! `play:ms` lets it run for so long, painting what changes, and says how long each picture took.

use std::io::{BufRead as _, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use talia_native_page::{Engine, Fonts, Held, Input, Look, Mouse, Page, Painter, Size};

/// What of a page is in sight, in CSS pixels.
const IN_SIGHT: f32 = 900.0;

fn since(start: Instant) -> f64 {
    (start.elapsed().as_secs_f64() * 100_000.0).round() / 100.0
}

/// In megabytes, on Linux.
fn memory() -> u64 {
    let text = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    let pages = text.split(' ').nth(1).and_then(|pages| pages.parse().ok());
    pages.map_or(0, |pages: u64| pages * 4 / 1024)
}

struct Tools {
    fonts: Fonts,
    painter: Painter,
    engine: Engine,
    began: Instant,
}

impl Tools {
    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    /// Runs a page and paints it as the app does.
    fn play(&mut self, page: &mut Page, clock: &mut Duration, until: Duration) -> String {
        let mut took = Vec::new();
        let mut pixels = Vec::new();
        while let Some(next) = page.wakes_at().filter(|next| *next <= until) {
            *clock = next.max(*clock);
            let start = Instant::now();
            page.tick(*clock);
            if let Some(rows) = page.changes() {
                page.paint(&mut self.painter, rows, &mut pixels);
            }
            took.push(since(start));
        }
        *clock = until;
        took.sort_by(f64::total_cmp);
        let of = |part: usize| took.get(took.len() * part / 100).copied().unwrap_or(0.0);
        let count = took.len();
        format!("{count} pictures, median {} ms, 95% {} ms", of(50), of(95))
    }

    fn page(&mut self, line: &str) -> Option<serde_json::Value> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [file, width, look, scale, out, ref acts @ ..] = parts[..] else {
            return None;
        };
        let size = Size {
            width: width.parse().ok()?,
            scale: scale.parse().ok()?,
        };
        let html = std::fs::read_to_string(file).ok()?;
        let look = Look {
            dark: look == "dark",
            variables: String::new(),
        };
        self.engine.prepare();
        let now = self.now();
        let start = Instant::now();
        let mut page = match Page::open(&html, &look, &self.fonts, &mut self.engine, size, now) {
            Ok(page) => page,
            Err(why) => return Some(json!({ "file": file, "refused": why.to_string() })),
        };
        let lacks = page.lacks().map(ToString::to_string);
        let laid_out = since(start);
        let (wide, tall) = page.pixels();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small number"
        )]
        let sight = ((IN_SIGHT * size.scale) as u32).min(tall);
        let mut pixels = Vec::new();
        page.paint(&mut self.painter, 0..sight, &mut pixels);
        let opened = since(start);

        if !acts.is_empty() {
            let mut clock = self.now();
            let mut hints = Vec::new();
            for (number, act) in acts.iter().enumerate() {
                if let Some(time) = act.strip_prefix("play:") {
                    let until = clock + Duration::from_millis(time.parse().ok()?);
                    hints.push(self.play(&mut page, &mut clock, until));
                    continue;
                }
                act_out(&mut page, act, &mut clock)?;
                hints.extend(page.told().iter().map(|told| format!("{told:?}")));
                let tall = page.pixels().1;
                page.paint(&mut self.painter, 0..tall, &mut pixels);
                write(&format!("{out}.{}.png", number + 1), &pixels, page.pixels())?;
            }
            return Some(json!({ "file": file, "acts": acts, "told": hints }));
        }

        page.changes();
        let mut moves = Vec::new();
        let mut redraws = Vec::new();
        for row in 0..12_u8 {
            for column in 0..8_u8 {
                let mouse = Mouse {
                    x: size.width * (f32::from(column) + 0.5) / 8.0,
                    y: page.height() * (f32::from(row) + 0.5) / 12.0,
                    ..Mouse::default()
                };
                let at = Instant::now();
                let changed = page.input(Input::Move(mouse), self.now());
                moves.push(since(at));
                if changed && let Some(rows) = page.changes() {
                    let rows = rows.start.min(sight)..rows.end.min(sight);
                    if !rows.is_empty() {
                        page.paint(&mut self.painter, rows, &mut pixels);
                    }
                    redraws.push(since(at));
                }
            }
        }
        moves.sort_by(f64::total_cmp);
        redraws.sort_by(f64::total_cmp);
        page.input(Input::Leave(Mouse::default()), self.now());

        let at = Instant::now();
        page.paint(&mut self.painter, 0..tall, &mut pixels);
        let whole = since(at);
        write(out, &pixels, (wide, tall))?;
        let places: Vec<_> = page.places();
        let places: Vec<_> = places
            .iter()
            .map(|(tag, [x, y, width, height])| json!([tag, x, y, width, height]))
            .collect();
        std::fs::write(format!("{out}.json"), json!(places).to_string()).ok()?;
        Some(json!({
            "file": file, "lacks": lacks, "bytes": html.len(), "height": page.height(), "laid": laid_out,
            "opened": opened, "whole": whole, "move": moves[moves.len() / 2],
            "worst": moves[moves.len() - 1], "redraw": redraws.last(),
            "redraws": redraws.len(), "scrollers": page.scrollers().len(), "memory": memory(),
        }))
    }
}

fn write(file: &str, pixels: &[u8], (wide, tall): (u32, u32)) -> Option<()> {
    let picture = std::fs::File::create(file).ok()?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(picture), wide, tall);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(pixels).ok()
}

/// Does one thing to the page and lets half a second of its time pass.
fn act_out(page: &mut Page, act: &str, clock: &mut Duration) -> Option<()> {
    let (kind, rest) = act.split_once(':')?;
    if kind == "key" {
        for down in [true, false] {
            let key = Input::Key {
                down,
                key: rest.to_owned(),
                code: rest.to_owned(),
                text: None,
                again: false,
                held: Held::default(),
            };
            page.input(key, *clock);
        }
    } else {
        let numbers: Vec<f32> = rest.split(',').filter_map(|n| n.parse().ok()).collect();
        let mouse = Mouse {
            x: *numbers.first()?,
            y: *numbers.get(1)?,
            ..Mouse::default()
        };
        let pressed = Mouse {
            buttons: 1,
            ..mouse
        };
        let is_held = matches!(kind, "drag" | "up");
        page.input(Input::Move(if is_held { pressed } else { mouse }), *clock);
        if matches!(kind, "click" | "down") {
            page.input(Input::Down(pressed, 0), *clock);
        }
        if matches!(kind, "click" | "up") {
            page.input(Input::Up(mouse, 0), *clock);
        }
        if kind == "wheel" {
            let down = f64::from(*numbers.get(2)?);
            page.input(Input::Wheel(mouse, 0.0, down), *clock);
        }
    }
    let until = *clock + Duration::from_millis(500);
    while let Some(next) = page.wakes_at().filter(|next| *next <= until) {
        *clock = next.max(*clock + Duration::from_millis(1));
        page.tick(*clock);
    }
    *clock = until;
    page.tick(until);
    Some(())
}

fn main() {
    // Fonts to use instead of the system's, for the same measures everywhere.
    let files: Vec<Arc<[u8]>> = std::env::args()
        .skip(1)
        .filter_map(|file| std::fs::read(file).ok().map(Arc::from))
        .collect();
    let began = Instant::now();
    let mut tools = Tools {
        fonts: if files.is_empty() {
            // What Chromium takes on a Linux without fonts of its own
            Fonts::new([]).with_generic(&["Liberation Sans"], &["Liberation Mono"])
        } else {
            Fonts::only(files)
        },
        painter: Painter::default(),
        engine: Engine::default(),
        began,
    };
    eprintln!("fonts found in {} ms", since(began));
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tools.page(&line)));
        let text = match done {
            Ok(Some(value)) => value.to_string(),
            Ok(None) => json!({ "file": line, "failed": "read" }).to_string(),
            Err(_) => json!({ "file": line, "failed": "panic" }).to_string(),
        };
        let _ = writeln!(std::io::stdout(), "{text}");
    }
}
