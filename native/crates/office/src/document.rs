//! A Word document: its pages as pictures, and their words.
//!
//! Places are in points of the page at its full size, counted from its top left corner: 96 to an
//! inch, as the engine counts.

use std::collections::BTreeMap;
use std::rc::Rc;

use betteroffice_docx::fonts::OpenOptions;
use betteroffice_docx::{DisplayList, DisplayPage, Error, Primitive, RenderedPage};
use serde_json::Number;

pub use crate::check::MAX_PAGES;
use crate::slides::Line;
use crate::{Picture, Refused, check, decoded, fonts};

/// So many pages are kept laid out at once: each takes up to a few megabytes.
const KEPT: usize = 100;
/// No page gives more text than this, in characters, nor in more lines.
const MAX_CHARS: usize = 200_000;
const MAX_LINES: usize = 20_000;
/// The engine numbers what is in a text box so far apart.
const RUNS: u64 = 1_000_000;

pub struct Document {
    document: betteroffice_docx::Document,
    /// Only its beginning is here: all of it is too long.
    is_cut: bool,
}

/// Draws a page of the list, so many pixels to a point.
type Draw<'a> = &'a dyn Fn(&DisplayList, usize, f32) -> Result<RenderedPage, Error>;

/// A document that is laid out. Only pages around the one it was laid out for can be drawn.
pub struct Laid<'a> {
    list: Rc<DisplayList>,
    draw: Draw<'a>,
}

impl Document {
    /// # Errors
    /// When the file is no document, is locked, or is over a limit.
    pub fn open(bytes: &[u8]) -> Result<Self, Refused> {
        let instead = check::document(bytes)?;
        let options = OpenOptions {
            font_source: fonts::of_documents(),
            ..OpenOptions::default()
        };
        let bytes = instead.as_ref().map_or(bytes, |instead| &instead.file);
        let document = betteroffice_docx::Document::open_with_options(bytes, &options)
            .map_err(|_| Refused::Damaged)?;
        Ok(Self {
            document,
            is_cut: instead.is_some_and(|instead| instead.is_cut),
        })
    }

    #[must_use]
    pub fn is_cut(&self) -> bool {
        self.is_cut
    }

    /// Lays the document out for what is done with the pages around `page`.
    ///
    /// # Errors
    /// When it cannot be laid out.
    pub fn laid_out<T>(
        &self,
        page: usize,
        then: impl FnOnce(&Laid<'_>) -> T,
    ) -> Result<T, Refused> {
        // A search goes forward.
        let first = page.saturating_sub(KEPT / 5);
        let near = first..first + KEPT;
        self.document
            .with_render_layout(
                |layout| Ok::<_, Error>(layout.display(&|page| near.contains(&page))),
                |list, draw| Ok(then(&Laid { list, draw })),
            )
            .map_err(|_| Refused::Damaged)
    }
}

impl Laid<'_> {
    /// The width and height of the first pages, and how many there are in all.
    #[must_use]
    pub fn sizes(&self) -> (Vec<[f32; 2]>, usize) {
        let pages = { self.list.pages.iter().take(MAX_PAGES) };
        let sizes = pages.map(|page| [&page.width, &page.height].map(|side| short(number(side))));
        (sizes.collect(), self.list.pages.len())
    }

    /// Whether this page can be drawn and read as the document is laid out now.
    #[must_use]
    pub fn has(&self, page: usize) -> bool {
        self.list.pages.get(page).is_none_or(|page| !page.unbuilt)
    }

    /// A page, `scale` pixels to a point; fewer when that is too much for the engine. None when it
    /// cannot be drawn.
    #[must_use]
    pub fn draw(&self, page: usize, scale: f32) -> Option<Picture> {
        let tries = [scale, scale.min(1.0), scale.min(0.5)];
        tries.into_iter().find_map(|scale| {
            let drawn = (self.draw)(&self.list, page, scale).ok()?;
            let (rgba, line, [width, height]) = decoded(&drawn.bytes)?;
            (line == width * 4).then_some(Picture {
                width: u32::try_from(width).ok()?,
                height: u32::try_from(height).ok()?,
                rgba,
            })
        })
    }

    /// The text of a page: the header, what stands on it, the notes and the footer. A line that
    /// goes on in the next one ends without "\n". None for a page there is not.
    #[must_use]
    pub fn lines(&self, page: usize) -> Option<Vec<Line>> {
        let page = self.list.pages.get(page)?;
        let mut lines = Vec::new();
        for part in parts(page) {
            read(part, &mut lines);
        }
        Some(lines)
    }
}

/// What is on a page, in the order it is read. A watermark is left out.
fn parts(page: &DisplayPage) -> Vec<&[Primitive]> {
    let mark = { page.watermark_primitive_count }.unwrap_or(0);
    let mut parts: Vec<&[Primitive]> = Vec::new();
    parts.extend(page.header.as_ref().map(|part| &*part.primitives));
    parts.extend(page.primitives.get(mark..));
    parts.extend(page.note_areas.iter().map(|part| &*part.primitives));
    parts.extend(page.footer.as_ref().map(|part| &*part.primitives));
    parts
}

fn number(value: &Number) -> f64 {
    value.as_f64().unwrap_or_default()
}

#[expect(clippy::cast_possible_truncation, reason = "a place on a page")]
fn short(value: f64) -> f32 {
    value as f32
}

#[expect(clippy::cast_precision_loss, reason = "the characters of a line")]
fn count(of: usize) -> f64 {
    of as f64
}

/// Text that is set in one go.
struct Piece<'a> {
    text: &'a str,
    /// Where each character begins, and where the last one ends.
    xs: Vec<f64>,
    baseline: f64,
    /// How large the letters are.
    size: f64,
    is_leftward: bool,
    rotation: f64,
    /// The line it is in: its paragraph, the number of the line and the cell of a table.
    line: (Option<&'a str>, Option<String>, Option<u64>, String),
    /// The number or the sign before a point of a list.
    is_marker: bool,
    start: Option<i64>,
    end: Option<i64>,
    order: Option<u64>,
}

impl Piece<'_> {
    fn span(&self) -> [f64; 2] {
        let least = self.xs.iter().copied().fold(f64::MAX, f64::min);
        let most = self.xs.iter().copied().fold(f64::MIN, f64::max);
        [least, most]
    }

    /// Whether `next` is what is read right after it.
    fn goes_on_in(&self, next: &Self) -> bool {
        if self.end.is_some() {
            return next.start == self.end;
        }
        // Text without a place in the document, as that of a text box, is numbered.
        let (Some(order), Some(then), None) = (self.order, next.order, next.start) else {
            return false;
        };
        let after = order.saturating_add(1);
        let is_same = (&self.line.0, &self.line.1) == (&next.line.0, &next.line.1);
        is_same && then >= after && then <= (after / RUNS + 1).saturating_mul(RUNS)
    }

    /// Whether there is room between the two that no space fills.
    fn is_apart_from(&self, next: &Self) -> bool {
        if self.text.ends_with(char::is_whitespace) || next.text.starts_with(char::is_whitespace) {
            return false;
        }
        let ([left, right], [from, to]) = (self.span(), next.span());
        self.is_marker || (from - right).max(left - to) > next.size * 0.35
    }
}

fn piece(of: &Primitive) -> Option<Piece<'_>> {
    let (text, xs, baseline, size, rtl, rotation, attrs) = match of {
        Primitive::GlyphRun(run) => {
            // An accent stands off the line and takes no room.
            let on_line = { run.glyphs.iter() }.find(|glyph| glyph.advance != 0.0);
            let baseline = on_line.or(run.glyphs.first())?.y;
            let is_leftward = is_leftward(run.rtl, run.attrs.bidi_level);
            let glyphs = { run.glyphs.iter() }.map(|glyph| (glyph.cluster, glyph.x, glyph.advance));
            let xs = clusters(&run.text, glyphs, is_leftward);
            let turned = &run.rotation_deg;
            (
                &run.text, xs, baseline, run.size, run.rtl, turned, &run.attrs,
            )
        }
        Primitive::Text(run) => {
            let is_leftward = is_leftward(run.rtl, run.attrs.bidi_level);
            let glyphs = [(0, number(&run.x), number(&run.width))];
            let xs = clusters(&run.text, glyphs.into_iter(), is_leftward);
            let size = { run.font.split_whitespace() }.find_map(|word| {
                let size = word.split('/').next()?.strip_suffix("px")?;
                size.parse::<f64>().ok()
            });
            let (baseline, turned) = (number(&run.baseline_y), &run.rotation_deg);
            let size = size.unwrap_or(16.0);
            (&run.text, xs, baseline, size, run.rtl, turned, &run.attrs)
        }
        _ => return None,
    };
    if text.is_empty() || attrs.decorative == Some(true) {
        return None;
    }
    let cell = attrs.cell.as_deref().map_or_else(String::new, |cell| {
        let place = || format!("{},{}", cell.row, cell.col);
        cell.cell_id.clone().unwrap_or_else(place)
    });
    let block = attrs.block_id.as_ref().map(Number::to_string);
    Some(Piece {
        text,
        xs,
        baseline,
        size,
        is_leftward: is_leftward(rtl, attrs.bidi_level),
        rotation: rotation.as_ref().map_or(0.0, number),
        line: (attrs.block_key.as_deref(), block, attrs.line_index, cell),
        is_marker: attrs.list_marker == Some(true),
        start: attrs.doc_start,
        end: attrs.doc_end,
        order: attrs.logical_order,
    })
}

fn is_leftward(rtl: Option<bool>, level: Option<u8>) -> bool {
    rtl == Some(true) || level.unwrap_or(0) % 2 == 1
}

/// Where each character begins and the last one ends, by what the signs that are drawn stand for:
/// the byte of the text, where the sign begins and how wide it is. The letters of one sign share it.
fn clusters(
    text: &str,
    signs: impl Iterator<Item = (u32, f64, f64)>,
    is_leftward: bool,
) -> Vec<f64> {
    let mut rooms: BTreeMap<usize, [f64; 2]> = BTreeMap::new();
    for (at, x, width) in signs {
        let at = usize::try_from(at).unwrap_or(usize::MAX);
        let room = rooms.entry(at).or_insert([f64::MAX, f64::MIN]);
        *room = [room[0].min(x), room[1].max(x + width)];
    }
    let ends = rooms.keys().copied().skip(1).chain([usize::MAX]);
    let mut xs = Vec::new();
    let mut end = 0.0;
    for ((from, [left, right]), to) in rooms.iter().zip(ends) {
        // What comes before the first sign has no room.
        let from = if xs.is_empty() { 0 } else { *from };
        let letters = { text.char_indices() }.filter(|(at, _)| (from..to).contains(at));
        let letters = letters.count();
        let (begin, step) = if is_leftward {
            (*right, (left - right) / count(letters.max(1)))
        } else {
            (*left, (right - left) / count(letters.max(1)))
        };
        xs.extend((0..letters).map(|letter| begin + step * count(letter)));
        end = if is_leftward { *left } else { *right };
    }
    xs.push(end);
    xs
}

/// Takes the text of a part of a page.
fn read(drawn: &[Primitive], into: &mut Vec<Line>) {
    let mut lines: Vec<Vec<Piece<'_>>> = Vec::new();
    for piece in drawn.iter().filter_map(piece) {
        match lines.last_mut() {
            Some(line)
                if line[0].line == piece.line
                    && (line[0].baseline - piece.baseline).abs() < line[0].size * 0.6 =>
            {
                line.push(piece);
            }
            _ => lines.push(vec![piece]),
        }
    }
    // It is drawn from left to right, whichever way it is read.
    for line in &mut lines {
        if line.iter().all(|piece| piece.start.is_some()) {
            line.sort_by_key(|piece| piece.start);
        } else if line.iter().all(|piece| piece.order.is_some()) {
            line.sort_by_key(|piece| piece.order);
        }
    }
    let mut chars: usize = into.iter().map(|line| line.xs.len()).sum();
    for (index, line) in lines.iter().enumerate() {
        let next = { lines.get(index + 1) }.and_then(|line| line.first());
        let goes_on = { line.last().zip(next) }.is_some_and(|(last, next)| last.goes_on_in(next));
        for (at, piece) in line.iter().enumerate() {
            if into.len() >= MAX_LINES || chars >= MAX_CHARS {
                return;
            }
            chars += piece.xs.len();
            let before = at.checked_sub(1).map(|before| &line[before]);
            push(piece, before, into);
        }
        if let Some(last) = into.last_mut().filter(|_| !goes_on) {
            last.text.push('\n');
        }
    }
}

/// Puts a piece behind the one `before` it in the line, or begins one.
fn push(piece: &Piece<'_>, before: Option<&Piece<'_>>, into: &mut Vec<Line>) {
    let mut xs: Vec<f32> = piece.xs.iter().copied().map(short).collect();
    let (above, below) = (piece.size * 0.95, piece.size * 0.25);
    let (mut top, mut bottom) = (piece.baseline - above, piece.baseline + below);
    if piece.rotation != 0.0 {
        // It is taken as the box around it, turned about its middle.
        let [left, right] = piece.span();
        let (sin, cos) = piece.rotation.to_radians().sin_cos();
        let (wide, high) = (right - left, bottom - top);
        let (x, y) = (f64::midpoint(left, right), f64::midpoint(top, bottom));
        let across = (wide * cos).abs() + (high * sin).abs();
        let down = (wide * sin).abs() + (high * cos).abs();
        (top, bottom) = (y - down / 2.0, y + down / 2.0);
        let step = across / count((xs.len() - 1).max(1));
        for (index, place) in xs.iter_mut().enumerate() {
            *place = short(x - across / 2.0 + step * count(index));
        }
    }
    let (top, bottom) = (short(top), short(bottom));
    if ![top, bottom]
        .iter()
        .chain(&xs)
        .all(|place| place.is_finite())
    {
        return;
    }
    let text = { piece.text.chars() }.map(|one| if one.is_control() { ' ' } else { one });
    // Each letter may be a piece of its own, where a font of the computer is used.
    let is_joined = |before: &Piece<'_>| {
        before.is_leftward == piece.is_leftward && before.rotation == 0.0 && piece.rotation == 0.0
    };
    let is_apart = before.is_some_and(|before| before.is_apart_from(piece));
    match (before, into.last_mut()) {
        (Some(before), Some(line)) if is_joined(before) && !line.text.ends_with('\n') => {
            // The room between them is a sign of its own.
            if is_apart {
                line.text.push('\t');
            } else {
                line.xs.pop();
            }
            line.text.extend(text);
            line.xs.extend(xs);
            line.top = line.top.min(top);
            line.bottom = line.bottom.max(bottom);
        }
        (_, last) => {
            if let Some(last) = last.filter(|_| is_apart) {
                last.text.push('\t');
                let end = last.xs.last().copied().unwrap_or_default();
                last.xs.push(end);
            }
            into.push(Line {
                text: text.collect(),
                xs,
                top,
                bottom,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letters_of_one_sign_share_its_room_whichever_way_they_are_read() {
        // "fi" is drawn as one sign.
        let signs = [(0, 10.0, 4.0), (1, 14.0, 6.0), (3, 20.0, 5.0)];
        let xs = clusters("afib", signs.into_iter(), false);
        assert_eq!(xs, [10.0, 14.0, 17.0, 20.0, 25.0]);
        let signs = [(2, 10.0, 4.0), (0, 14.0, 6.0)];
        let xs = clusters("\u{5d0}\u{5d1}", signs.into_iter(), true);
        assert_eq!(xs, [20.0, 14.0, 10.0]);
        assert_eq!(clusters("", std::iter::empty(), false), [0.0]);
        // One sign for all, or places that are not in the text: each letter has one all the same.
        let xs = clusters("lamp", [(0, 10.0, 8.0)].into_iter(), false);
        assert_eq!(xs, [10.0, 12.0, 14.0, 16.0, 18.0]);
        let signs = [(2, 10.0, 4.0), (90, 14.0, 6.0)];
        assert_eq!(clusters("lamp", signs.into_iter(), false).len(), 5);
    }

    /// As the engine gives them where no font that it knows has the letters.
    #[test]
    fn letters_that_are_drawn_one_by_one_are_one_line() {
        let drawn = |letters: &str, places: [f64; 4], rtl: bool| {
            let letters: Vec<Primitive> = { letters.chars().zip(places).enumerate() }
                .map(|(at, (letter, x))| {
                    let one = serde_json::json!({
                        "kind": "text", "text": letter, "x": x, "baselineY": 40, "width": 5,
                        "font": "16px Arial", "color": "#000000", "rtl": rtl,
                        "docStart": at, "docEnd": at + 1,
                    });
                    serde_json::from_value(one).expect("a piece")
                })
                .collect();
            let mut lines = Vec::new();
            read(&letters, &mut lines);
            lines
        };
        let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
        for (letters, places, rtl, xs) in [
            (
                "lamp",
                [10.0, 15.0, 20.0, 25.0],
                false,
                [10.0, 15.0, 20.0, 25.0, 30.0],
            ),
            (
                hebrew,
                [25.0, 20.0, 15.0, 10.0],
                true,
                [30.0, 25.0, 20.0, 15.0, 10.0],
            ),
        ] {
            let lines = drawn(letters, places, rtl);
            let [line] = lines.as_slice() else {
                panic!("{lines:?}");
            };
            assert_eq!(line.text, format!("{letters}\n"));
            assert_eq!(line.xs, xs);
        }
    }
}
