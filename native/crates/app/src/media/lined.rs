//! Pictures in a line of an answer: in a table's cell, a heading, a link, bold words, and small
//! ones between words. The toolkit draws the alternative words of those; once such a picture is
//! here it stands in the place of its words, which stay what is copied and searched. One that is
//! not here, or cannot be had, shows its words.

use std::hash::Hash;

use rune::{InlineAlign, InlineBox};
use rune_kit::{InlineBoxItem, InlineDecorations};
use talia_native_client::pictures::held::{self, Held, Place};

use super::*;
use crate::{broadcast_view, links_view};

/// A picture between words is a sign among them up to this size; a larger one has its own line.
const SIGN: (f32, f32) = (240.0, 48.0);
/// How wide one in a cell is at least and at most, where the picture itself is that wide.
const CELL: (f32, f32) = (96.0, 360.0);
/// What a cell keeps beside it.
const CELL_PADDING: f32 = 24.0;

/// The pictures of a text that stand in its lines, with the text in which they are marked.
pub(crate) struct Lined {
    pub words: String,
    shown: Vec<(Held, Image, (f32, f32))>,
}

/// None where the text has none that is here.
pub(crate) fn lined(
    look: &Look,
    words: &str,
    seen: &viewer::Seen,
    beside: Option<&str>,
) -> Option<Lined> {
    of(words, |one| {
        if one.place == Place::Alone || played_as(&one.source).is_some() {
            return None;
        }
        let image = seen.picture(&viewer::kept(beside, &one.source))?.clone();
        let [width, height] = image.size()?;
        #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
        let (width, height) = (width.max(1) as f32, height.max(1) as f32);
        if one.place == Place::Beside && (width > SIGN.0 || height > SIGN.1) {
            return None;
        }
        #[expect(clippy::cast_precision_loss, reason = "a count of columns")]
        let most = one.table.map_or(INLINE, |table| {
            (look.column / table.columns.max(1) as f32 - CELL_PADDING).clamp(CELL.0, CELL.1)
        });
        let wide = width.min(most).min(INLINE * width / height);
        Some((image, (wide, wide * height / width)))
    })
}

/// Those of the pictures of `words` that `place` gives a size, in points.
pub(crate) fn of(
    words: &str,
    place: impl Fn(&Held) -> Option<(Image, (f32, f32))>,
) -> Option<Lined> {
    let shown = held::held(words).into_iter().filter_map(|one| {
        let (image, size) = place(&one)?;
        Some((one, image, size))
    });
    let shown: Vec<_> = shown.collect();
    if shown.is_empty() {
        return None;
    }
    let marked: Vec<Held> = shown.iter().map(|(one, ..)| one.clone()).collect();
    Some(Lined {
        words: held::marked(words, &marked),
        shown,
    })
}

impl Lined {
    /// Draws them in `markdown`, which is made of [`Self::words`].
    pub(crate) fn written(self, markdown: Markdown, item: &str, beside: Option<&str>) -> Markdown {
        let (item, beside) = (item.to_owned(), beside.map(str::to_owned));
        let of = (item.clone(), beside.clone());
        self.drawn(markdown, of, move |one, image, size| {
            picture(one, image, size, &item, beside.as_deref())
        })
    }

    /// The same, each drawn by `draw`, which gives another picture only where `of` is another.
    pub(crate) fn drawn(
        self,
        markdown: Markdown,
        of: impl Hash,
        draw: impl Fn(&Held, &Image, (f32, f32)) -> El + 'static,
    ) -> Markdown {
        let key: Vec<_> = { self.shown.iter() }
            .map(|(one, _, (wide, high))| {
                let size = (wide.to_bits(), high.to_bits());
                (one.source.clone(), one.link.clone(), size)
            })
            .collect();
        let key = (key, of);
        let shown = self.shown;
        let markdown = markdown.on_inline_text(move |_, text| {
            let mut out = InlineDecorations::new();
            for mark in held::marks(text) {
                let Some((one, image, size)) = shown.get(mark.number) else {
                    continue;
                };
                let nothing = |range| {
                    let none = InlineBoxItem::replace(range, InlineBox::new(0.0, 0.0), el());
                    none.copy_replaced(false).a11y_exclude_replaced(true)
                };
                let align = if size.1 > SIGN.1 {
                    InlineAlign::Baseline
                } else {
                    InlineAlign::TextCenter
                };
                let slot = InlineBox::new(size.0, size.1).align(align);
                let picture = draw(one, image, *size);
                let words = mark.before.end..mark.after.start;
                if words.is_empty() {
                    // It has no words: it takes the place of its mark.
                    let picture = InlineBoxItem::replace(mark.before, slot, picture);
                    out.push_inline_box(picture.copy_replaced(false).a11y_exclude_replaced(true));
                } else {
                    let picture = InlineBoxItem::replace(words, slot, picture);
                    out.push_inline_box(nothing(mark.before));
                    out.push_inline_box(picture.a11y_exclude_replaced(true));
                }
                out.push_inline_box(nothing(mark.after));
            }
            out
        });
        // While names are hidden nothing may be kept from the frame before.
        if broadcast_view::hiding() {
            markdown
        } else {
            markdown.on_inline_text_key(key)
        }
    }
}

/// A picture at this size.
pub(crate) fn sized(image: &Image, size: (f32, f32)) -> El {
    el().size(size.0, size.1)
        .radius(4.0)
        .pixels_fit(image.pixels(), SurfaceFit::Fit)
}

fn picture(one: &Held, image: &Image, size: (f32, f32), item: &str, beside: Option<&str>) -> El {
    let shown = opening(sized(image, size), &one.source, &one.alt, item, beside);
    match one.link.clone() {
        // It is what the link shows.
        Some(link) => shown
            .role("link")
            .label(if one.alt.is_empty() { &link } else { &one.alt }.clone())
            .on_press(move |app: &mut App, tx: &mut Tx| links_view::press(app, &link, tx)),
        None => shown,
    }
}
