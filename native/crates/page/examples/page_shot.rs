//! Pages from files into pictures, with the time each step takes, to compare them with a
//! browser's (`native/scripts/pages`). One line per page on standard input:
//! `<html file> <width> <dark|light> <scale> <png file>`; one JSON line back for each.

use std::io::{BufRead as _, Write as _};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use talia_native_page::{Fonts, Input, Look, Mouse, Page, Painter, Size};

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
    began: Instant,
}

impl Tools {
    fn now(&self) -> Duration {
        self.began.elapsed()
    }

    fn page(&mut self, line: &str) -> Option<serde_json::Value> {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [file, width, look, scale, out] = parts[..] else {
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
        let start = Instant::now();
        let mut page = match Page::open(&html, &look, &self.fonts, size, self.now()) {
            Ok(page) => page,
            Err(why) => return Some(json!({ "file": file, "refused": why.to_string() })),
        };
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
                if changed {
                    page.paint(&mut self.painter, 0..sight, &mut pixels);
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
        let picture = std::fs::File::create(out).ok()?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(picture), wide, tall);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder
            .write_header()
            .ok()?
            .write_image_data(&pixels)
            .ok()?;
        let places: Vec<_> = page.places();
        let places: Vec<_> = places
            .iter()
            .map(|(tag, [x, y, width, height])| json!([tag, x, y, width, height]))
            .collect();
        std::fs::write(format!("{out}.json"), json!(places).to_string()).ok()?;
        Some(json!({
            "file": file, "bytes": html.len(), "height": page.height(), "laid": laid_out,
            "opened": opened, "whole": whole, "move": moves[moves.len() / 2],
            "worst": moves[moves.len() - 1], "redraw": redraws.last(),
            "redraws": redraws.len(), "scrollers": page.scrollers().len(), "memory": memory(),
        }))
    }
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
            Fonts::new([])
        } else {
            Fonts::only(files)
        },
        painter: Painter::default(),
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
