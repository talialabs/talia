//! The letters on a canvas.

use std::collections::HashMap;
use std::rc::Rc;

use anyrender::Glyph;
use blitz_dom::FontContext;
use kurbo::{Affine, Rect};
use parley::{
    FontFamily, FontStyle, FontWeight, FontWidth, LayoutContext, PositionedLayoutItem,
    StyleProperty, TextWrapMode,
};
use peniko::FontData;
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::raw::TableProvider as _;
use skrifa::{FontRef, GlyphId, MetadataProvider as _};

/// How many lines are remembered: a chart writes the same ones each time.
const MOST_LINES: usize = 1_000;

/// What `font` and the spacings say.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Font {
    pub(super) family: String,
    pub(super) size: f64,
    pub(super) weight: FontWeight,
    pub(super) style: FontStyle,
    pub(super) width: FontWidth,
    pub(super) letter_spacing: f64,
    pub(super) word_spacing: f64,
}

impl Default for Font {
    fn default() -> Self {
        Self {
            family: "sans-serif".to_owned(),
            size: 10.0,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
            width: FontWidth::NORMAL,
            letter_spacing: 0.0,
            word_spacing: 0.0,
        }
    }
}

/// Which line of the letters is where the script puts them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Baseline {
    Top,
    Hanging,
    Middle,
    #[default]
    Alphabetic,
    Ideographic,
    Bottom,
}

/// Letters of one font.
pub(super) struct Run {
    pub(super) font: FontData,
    pub(super) size: f32,
    pub(super) coords: Vec<i16>,
    pub(super) skew: Option<Affine>,
    pub(super) glyphs: Vec<Glyph>,
}

/// A line of text, its own line at y = 0. Down is more.
pub(super) struct Line {
    pub(super) runs: Vec<Run>,
    pub(super) width: f64,
    /// What the letters cover.
    pub(super) ink: Rect,
    /// How far the font reaches up and down, both positive.
    pub(super) ascent: f64,
    pub(super) descent: f64,
    /// The same, made to be as high as the font's size together.
    pub(super) typo: (f64, f64),
    pub(super) size: f64,
}

impl Line {
    /// How far below the place given for this line of the letters their own line is, as Chromium
    /// has it (`TextMetrics::GetFontBaseline`).
    pub(super) fn baseline(&self, wanted: Baseline) -> f64 {
        match wanted {
            Baseline::Top => self.typo.0,
            Baseline::Hanging => self.ascent * 0.8,
            Baseline::Middle => (self.typo.0 - self.typo.1) / 2.0,
            Baseline::Alphabetic => 0.0,
            Baseline::Ideographic => -self.descent,
            Baseline::Bottom => -self.typo.1,
        }
    }
}

/// The lines that were written lately.
#[derive(Default)]
pub(super) struct Lines {
    layouts: LayoutContext<()>,
    kept: HashMap<(String, String), Rc<Line>>,
}

/// What the letters of a run cover, from where it begins.
fn ink(font: &FontRef<'_>, run: &Run, ascent: f64) -> Option<Rect> {
    let coords = run
        .coords
        .iter()
        .map(|coord| NormalizedCoord::from_bits(*coord));
    let coords: Vec<_> = coords.collect();
    let metrics = font.glyph_metrics(Size::new(run.size), LocationRef::new(&coords));
    let boxes = run.glyphs.iter().filter_map(|glyph| {
        let id = GlyphId::new(glyph.id);
        let (x, y) = (f64::from(glyph.x), f64::from(glyph.y));
        let rect = match metrics.bounds(id) {
            Some(own) => Rect::new(
                x + f64::from(own.x_min),
                y - f64::from(own.y_max),
                x + f64::from(own.x_max),
                y - f64::from(own.y_min),
            ),
            // A picture for a letter
            None => {
                let wide = f64::from(metrics.advance_width(id).unwrap_or(run.size));
                Rect::new(x, y - ascent, x + wide, y)
            }
        };
        (!rect.is_zero_area()).then_some(rect)
    });
    boxes.reduce(|all, one| all.union(one))
}

impl Lines {
    fn shape(
        &mut self,
        fonts: &mut FontContext,
        font: &Font,
        text: &str,
    ) -> (Vec<Run>, f64, f64, f64) {
        let mut builder = self.layouts.ranged_builder(fonts, text, 1.0, false);
        builder.push_default(StyleProperty::FontFamily(FontFamily::Source(
            font.family.as_str().into(),
        )));
        builder.push_default(StyleProperty::FontSize(font.size as f32));
        builder.push_default(StyleProperty::FontWeight(font.weight));
        builder.push_default(StyleProperty::FontStyle(font.style));
        builder.push_default(StyleProperty::FontWidth(font.width));
        builder.push_default(StyleProperty::LetterSpacing(font.letter_spacing as f32));
        builder.push_default(StyleProperty::WordSpacing(font.word_spacing as f32));
        builder.push_default(StyleProperty::TextWrapMode(TextWrapMode::NoWrap));
        let mut layout = builder.build(text);
        layout.break_all_lines(None);
        let mut runs = Vec::new();
        let (mut ascent, mut descent) = (0.0, 0.0);
        if let Some(line) = layout.lines().next() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else {
                    continue;
                };
                let run = glyphs.run();
                if runs.is_empty() {
                    let metrics = run.font_metrics();
                    (ascent, descent) = (f64::from(metrics.ascent), f64::from(metrics.descent));
                }
                let own_line = glyphs.baseline();
                let skew = run.synthesis().skew();
                let skew = skew.map(|angle| f64::from(-angle.to_radians().tan()));
                runs.push(Run {
                    font: run.font().clone(),
                    size: run.font_size(),
                    coords: run
                        .normalized_coords()
                        .iter()
                        .map(|coord| coord.to_bits())
                        .collect(),
                    skew: skew.map(|skew| Affine::skew(skew, 0.0)),
                    glyphs: glyphs
                        .positioned_glyphs()
                        .map(|glyph| Glyph {
                            id: glyph.id,
                            x: glyph.x,
                            y: glyph.y - own_line,
                        })
                        .collect(),
                });
            }
        }
        (runs, f64::from(layout.full_width()), ascent, descent)
    }

    /// The text as one line.
    pub(super) fn line(&mut self, fonts: &mut FontContext, font: &Font, text: &str) -> Rc<Line> {
        // All white space is a space, and none of it is left out.
        let text: String = text
            .chars()
            .map(|c| if c.is_ascii_whitespace() { ' ' } else { c })
            .collect();
        let key = (format!("{font:?}"), text);
        if let Some(line) = self.kept.get(&key) {
            return Rc::clone(line);
        }
        let text = &key.1;
        // The font itself says how high the letters are, not one that stands in for a sign.
        let (first, _, ascent, descent) = self.shape(fonts, font, "x");
        // Chromium's way of not losing the lowest row of letters to the rounding.
        let is_cut = descent.round() < descent && ascent.round() >= 1.0;
        let lost = if is_cut { 1.0 } else { 0.0 };
        let (ascent, descent) = (ascent.round() - lost, descent.round() + lost);
        let typo = first.first().and_then(|run| {
            let font = FontRef::from_index(run.font.data.as_ref(), run.font.index).ok()?;
            let os2 = font.os2().ok()?;
            Some((
                f64::from(os2.s_typo_ascender()),
                -f64::from(os2.s_typo_descender()),
            ))
        });
        let (up, down) = typo
            .filter(|(up, down)| *up >= 0.0 && up + down > 0.0 && *down >= 0.0)
            .unwrap_or((ascent, descent));
        let up = if up + down > 0.0 {
            font.size * up / (up + down)
        } else {
            font.size
        };
        let (runs, width, ..) = if text.is_empty() {
            Default::default()
        } else {
            self.shape(fonts, font, text)
        };
        let covered = runs.iter().filter_map(|run| {
            let font = FontRef::from_index(run.font.data.as_ref(), run.font.index).ok()?;
            ink(&font, run, ascent)
        });
        let line = Rc::new(Line {
            ink: covered
                .reduce(|all, one| all.union(one))
                .unwrap_or(Rect::ZERO),
            runs,
            width,
            ascent,
            descent,
            typo: (up, font.size - up),
            size: font.size,
        });
        if self.kept.len() >= MOST_LINES {
            self.kept.clear();
        }
        self.kept.insert(key, Rc::clone(&line));
        line
    }
}
