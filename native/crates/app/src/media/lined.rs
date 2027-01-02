//! Pictures in a line of an answer: in a table's cell, a heading, a link, bold words, and small
//! ones between words. The toolkit draws the alternative words of those; once such a picture is
//! here it stands in the place of its words, which stay what is copied and searched. One that is
//! not here yet has its room where its size is known; else it shows its words in a cell, a heading or
//! a link, and takes no room elsewhere. One that cannot be had is a small box that says so.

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
/// A box of one that cannot be had which is narrower has "Retry" under its words, and no sign.
const NARROW: f32 = 280.0;
/// How much of a narrow thread such a box takes in a cell.
const IN_TABLE: f32 = 0.55;
/// What a cell keeps beside it.
const CELL_PADDING: f32 = 24.0;

/// The pictures of a text that stand in its lines, with the text in which they are marked.
pub(crate) struct Lined {
    pub words: String,
    shown: Vec<(Held, Image, (f32, f32))>,
}

/// A picture's source, its link, which picture it is, and its size.
type Drawn = (String, Option<String>, [u8; 32], (u32, u32));

/// None where the text has none that is here. `room` is how wide the message is; what a list or
/// a quote moves in is not taken off.
pub(crate) fn lined(
    look: &Look,
    words: &str,
    main: &Main,
    item: &str,
    beside: Option<&str>,
    cwd: Option<&str>,
    room: f32,
) -> Option<Lined> {
    let seen = main.seen();
    of(words, |one| {
        if one.place == Place::Alone || played_as(&one.source).is_some() {
            return None;
        }
        #[expect(clippy::cast_precision_loss, reason = "a count of columns")]
        let most = one.table.map_or(INLINE.min(room), |table| {
            (look.column / table.columns.max(1) as f32 - CELL_PADDING).clamp(CELL.0, CELL.1)
        });
        if let Some(told) = told_of(one, main, beside, cwd) {
            // Unlike a picture it is there to be read and pressed: in a narrow thread it leaves
            // room for the column before it.
            let most = match one.table {
                Some(_) => most.min((room * IN_TABLE).max(CELL.0)),
                None => most,
            };
            return Some((stand(), told_size(&told, most, most < NARROW)));
        }
        let key = viewer::kept(beside, &one.source);
        let image = seen.picture(&key);
        let here = image.filter(|image| image.is_ready());
        let (image, (width, height)) = if let Some(image) = here {
            let [width, height] = image.size()?;
            (image.clone(), sides(main.own_size(&key, (width, height))))
        } else {
            if !viewer::pictured(&one.source, cwd) {
                return None;
            }
            let Some(shape) = main.picture_shape(beside, item, &one.source) else {
                // Where the toolkit would lift it out it takes no room before its size is known.
                return (one.place != Place::Line).then(|| (stand(), (0.0, 0.0)));
            };
            (stand(), sides(shape))
        };
        if one.place == Place::Beside && (width > SIGN.0 || height > SIGN.1) {
            return None;
        }
        let wide = width.min(most).min(INLINE * width / height);
        Some((image, (wide, wide * height / width)))
    })
}

/// What is said of one that is not here. None while it is only on its way.
fn told_of(one: &Held, main: &Main, beside: Option<&str>, cwd: Option<&str>) -> Option<Told> {
    let stand = stand_of(&one.source, main, beside, cwd)?;
    late::told(What::Image(&one.alt), &stand)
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
    pub(crate) fn written(
        self,
        look: &Look,
        markdown: Markdown,
        main: &Main,
        item: &str,
        beside: Option<&str>,
        cwd: Option<&str>,
    ) -> Markdown {
        let seen = main.seen();
        // By the source and the words that stand for it: what is said names it by these.
        let lost: HashMap<(String, String), Told> = { self.shown.iter() }
            .filter_map(|(one, ..)| {
                let told = told_of(one, main, beside, cwd)?;
                Some(((one.source.clone(), one.alt.clone()), told))
            })
            .collect();
        let coming: Vec<String> = { self.shown.iter() }
            .map(|(one, ..)| &one.source)
            .filter(|source| {
                let here = seen.picture(&viewer::kept(beside, source));
                !here.is_some_and(Image::is_ready)
            })
            .cloned()
            .collect();
        let bare = Bare::of(look);
        let (item, beside) = (item.to_owned(), beside.map(str::to_owned));
        let inks = [bare.ink, bare.failed, bare.fill, bare.line];
        let inks = (!lost.is_empty()).then(|| format!("{inks:?}"));
        let kept = (!lost.is_empty()).then(|| Kept::of(look.paint()));
        let said: Vec<Told> = { self.shown.iter() }
            .filter_map(|(one, ..)| lost.get(&(one.source.clone(), one.alt.clone())).cloned())
            .collect();
        let tried = seen.tried().map(str::to_owned);
        let of = (
            (item.clone(), beside.clone()),
            (said, coming.clone(), inks, tried.clone()),
        );
        let near = beside.clone();
        let is_tried = move |one: &Held| {
            tried.is_some() && tried == Some(viewer::kept(near.as_deref(), &one.source))
        };
        let of_tried = is_tried.clone();
        self.drawn(markdown, of, of_tried, move |one, image, size| {
            if size.0 <= 0.0 {
                return stands(el()).role("status").label("Loading image");
            }
            let is_tried = is_tried(one);
            let Some(told) = lost.get(&(one.source.clone(), one.alt.clone())) else {
                if coming.contains(&one.source) {
                    return bare.waits(el().size(size.0, size.1).radius(4.0));
                }
                let shown = picture(one, image, size, &item, beside.as_deref());
                return match is_tried {
                    true => shown.key(TRIED),
                    false => shown,
                };
            };
            let room = row()
                .size(size.0, size.1)
                .px(EDGE)
                .items_center()
                .radius(6.0);
            let of = Of {
                source: &one.source,
                alt: &one.alt,
                item: &item,
                beside: beside.as_deref(),
                tried: is_tried,
            };
            // As it was measured: where all of it does not fit in one way it stands in the other.
            let laid = match told_size(told, size.0, false).1 > size.1 {
                true => Laid::Under,
                false => Laid::Line,
            };
            let shown = bare.told(room, told, of, kept.as_ref(), laid);
            match one.link.clone() {
                Some(link) => shown
                    .role("link")
                    .focusable(true)
                    .on_press(move |app: &mut App, tx: &mut Tx| links_view::press(app, &link, tx)),
                None => shown,
            }
        })
    }

    /// What is drawn: a file that was written again is another picture under the same name.
    fn key(&self) -> Vec<Drawn> {
        let one = |(one, image, (wide, high)): &(Held, Image, (f32, f32))| {
            let size = (wide.to_bits(), high.to_bits());
            (one.source.clone(), one.link.clone(), image.id(), size)
        };
        self.shown.iter().map(one).collect()
    }

    /// The same, each drawn by `draw`, which gives another picture only where `of` is another, and
    /// has given the one that `is_tried` its key.
    pub(crate) fn drawn(
        self,
        markdown: Markdown,
        of: impl Hash,
        is_tried: impl Fn(&Held) -> bool + 'static,
        draw: impl Fn(&Held, &Image, (f32, f32)) -> El + 'static,
    ) -> Markdown {
        let key = (self.key(), of);
        let shown = self.shown;
        let markdown = markdown.on_inline_text(move |_, text| {
            let mut out = InlineDecorations::new();
            for (index, mark) in held::marks(text).into_iter().enumerate() {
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
                let mut picture = draw(one, image, *size);
                if index > 0 && !is_tried(one) {
                    // Each of a text has a key of its own.
                    picture = picture.key(format!("picture-{index}"));
                }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_written_again_at_the_same_size_is_drawn_anew() {
        let key = |shade: u8| {
            let image = ImageCache::new(Arc::new(|| {})).rgba(1, 1, vec![shade; 4]);
            let lined = of("![before](a.png) ![after](b.png)", |_| {
                Some((image.clone(), (1.0, 1.0)))
            });
            lined.expect("two pictures").key()
        };
        assert_eq!(key(1).len(), 2);
        assert_eq!(key(1), key(1));
        assert_ne!(key(1), key(2));
    }
}
