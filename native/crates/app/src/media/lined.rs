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
/// The narrowest in which "Retry" stands under words.
const LEAST: f32 = 120.0;
/// How much of a narrow thread such a box takes in a cell.
const IN_TABLE: f32 = 0.55;
/// What a cell keeps beside it.
const CELL_PADDING: f32 = 24.0;

/// What the boxes of pictures that cannot be had keep between them, one line under another.
const GAP: f32 = 8.0;

/// Where the picture of this number stands, in the words that `named` tells from others.
pub(super) fn spot(named: &str, at: usize) -> String {
    format!("{named}:{at}")
}

/// A picture in a line, or what stands for it.
pub(crate) struct Shown {
    /// Which one of the text's pictures it is.
    pub at: usize,
    pub one: Held,
    pub image: Image,
    pub size: (f32, f32),
    told: Option<Said>,
}

/// What is said in the place of one that is not here, and how.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Said {
    told: Told,
    laid: Laid,
    /// How much of the box the words may take, in whole points: a narrow thread shows no more.
    reach: u32,
    /// The box is as large as its words, and not as the picture.
    own: bool,
}

/// The pictures of a text that stand in its lines, with the text in which they are marked.
pub(crate) struct Lined {
    pub words: String,
    shown: Vec<Shown>,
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
    gathered(words, |one| {
        if one.place == Place::Alone || played_as(&one.source).is_some() {
            return None;
        }
        #[expect(clippy::cast_precision_loss, reason = "a count of columns")]
        let most = one.table.map_or(INLINE.min(room), |table| {
            (look.column / table.columns.max(1) as f32 - CELL_PADDING).clamp(CELL.0, CELL.1)
        });
        let fitted = |(width, height): (f32, f32)| {
            let wide = width.min(most).min(INLINE * width / height);
            (wide, wide * height / width)
        };
        let large = |(width, height): (f32, f32)| {
            one.place == Place::Beside && (width > SIGN.0 || height > SIGN.1)
        };
        if let Some(told) = told_of(one, main, beside, cwd) {
            let shape = main.picture_shape(beside, item, &one.source).map(sides);
            if shape.is_some_and(large) {
                return None;
            }
            // Unlike a picture it is there to be read and pressed: in a narrow thread it leaves
            // room for the column before it.
            let reach = match one.table {
                Some(_) => most.min((room * IN_TABLE).max(CELL.0)),
                None => most,
            };
            let (size, said) = say(told, shape.map(fitted), reach);
            return Some((stand(), size, Some(said)));
        }
        let key = viewer::kept(beside, &one.source);
        let image = seen.picture(&key);
        let here = image.filter(|image| image.is_ready());
        let (image, size) = if let Some(image) = here {
            let [width, height] = image.size()?;
            (image.clone(), sides(main.own_size(&key, (width, height))))
        } else {
            if !viewer::pictured(&one.source, cwd) {
                return None;
            }
            let Some(shape) = main.picture_shape(beside, item, &one.source) else {
                // Where the toolkit would lift it out it takes no room before its size is known.
                return (one.place != Place::Line).then(|| (stand(), (0.0, 0.0), None));
            };
            (stand(), sides(shape))
        };
        (!large(size)).then(|| (image, fitted(size), None))
    })
}

/// What is said of one that is not here. None while it is only on its way.
fn told_of(one: &Held, main: &Main, beside: Option<&str>, cwd: Option<&str>) -> Option<Told> {
    let stand = stand_of(&one.source, main, beside, cwd)?;
    late::told(What::Image(&one.alt), &stand)
}

/// How large the box is in which `told` stands, and how it stands there. Where the picture's size is
/// known it is that, and only as much higher as the words of a failure need. What only waits for the
/// connection never moves a line: where it has no room a sign stands for it.
fn say(told: Told, picture: Option<(f32, f32)>, reach: f32) -> ((f32, f32), Said) {
    let least = match told.retry {
        Some(_) => LEAST,
        None => CELL.0,
    };
    let measured = picture.and_then(|(wide, high)| {
        let within = wide.min(reach);
        let (_, needs) = told_size(&told, within, true);
        let in_line = within >= NARROW && told_size(&told, within, false).1 <= high;
        if within >= wide && needs + super::SIGN <= high {
            Some((Laid::Middle, high))
        } else if in_line {
            Some((Laid::Line, high))
        } else if within >= least && needs <= high {
            Some((Laid::Under, high))
        } else if !told.failed {
            Some((Laid::Sign, high))
        } else if wide >= least {
            Some((Laid::Under, needs))
        } else {
            None
        }
        .map(|(laid, high)| ((wide, high), laid, within))
    });
    let own = measured.is_none();
    let (size, laid, within) = measured.unwrap_or_else(|| {
        let size = told_size(&told, reach, reach < NARROW);
        // As it was measured: where all of it does not fit in one way it stands in the other.
        let laid = match told_size(&told, size.0, false).1 > size.1 {
            true => Laid::Under,
            false => Laid::Line,
        };
        (size, laid, size.0)
    });
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a few hundred points"
    )]
    let reach = within.ceil().max(0.0) as u32;
    let said = Said {
        told,
        laid,
        reach,
        own,
    };
    (size, said)
}

/// Those of the pictures of `words` that `place` gives a size, in points.
pub(crate) fn of(
    words: &str,
    place: impl Fn(&Held) -> Option<(Image, (f32, f32))>,
) -> Option<Lined> {
    gathered(words, |one| {
        place(one).map(|(image, size)| (image, size, None))
    })
}

fn gathered(
    words: &str,
    place: impl Fn(&Held) -> Option<(Image, (f32, f32), Option<Said>)>,
) -> Option<Lined> {
    let all = held::held(words).into_iter().enumerate();
    let shown = all.filter_map(|(at, one)| {
        let (image, size, told) = place(&one)?;
        Some(Shown {
            at,
            one,
            image,
            size,
            told,
        })
    });
    let shown: Vec<Shown> = shown.collect();
    if shown.is_empty() {
        return None;
    }
    let marked: Vec<Held> = shown.iter().map(|shown| shown.one.clone()).collect();
    Some(Lined {
        words: held::marked(words, &marked),
        shown,
    })
}

impl Lined {
    /// Whether the picture of this number stands in a line.
    pub(super) fn has(&self, at: usize) -> bool {
        self.shown.iter().any(|shown| shown.at == at)
    }

    /// Draws them in `markdown`, which is made of [`Self::words`]. `named` tells them from others of
    /// the message, as in [`inline`].
    pub(crate) fn written(
        self,
        look: &Look,
        markdown: Markdown,
        named: &str,
        main: &Main,
        item: &str,
        beside: Option<&str>,
    ) -> Markdown {
        let seen = main.seen();
        let coming: Vec<String> = { self.shown.iter() }
            .map(|shown| &shown.one.source)
            .filter(|source| {
                let here = seen.picture(&viewer::kept(beside, source));
                !here.is_some_and(Image::is_ready)
            })
            .cloned()
            .collect();
        let said: Vec<Said> = { self.shown.iter() }
            .filter_map(|shown| shown.told.clone())
            .collect();
        let bare = Bare::of(look);
        let (item, beside) = (item.to_owned(), beside.map(str::to_owned));
        let inks = [bare.ink, bare.failed, bare.fill, bare.line];
        let inks = (!said.is_empty()).then(|| format!("{inks:?}"));
        let kept = (!said.is_empty()).then(|| Kept::of(look.paint()));
        let (named, near) = (named.to_owned(), beside.clone());
        let place = move |shown: &Shown| {
            let key = viewer::kept(near.as_deref(), &shown.one.source);
            place_of(&key, &spot(&named, shown.at))
        };
        let tried = { self.shown.iter().map(&place) }.find(|place| seen.is_tried(place));
        let places: Vec<String> = self.shown.iter().map(&place).collect();
        let of = (
            (item.clone(), beside.clone(), places),
            (said, coming.clone(), inks, tried.clone()),
        );
        self.drawn(markdown, of, move |shown| {
            let (one, size, place) = (&shown.one, shown.size, place(shown));
            if size.0 <= 0.0 {
                let none = stands(el()).key(place);
                return none.role("status").label("Loading image");
            }
            let Some(said) = &shown.told else {
                if coming.contains(&one.source) {
                    let room = el().size(size.0, size.1).radius(4.0);
                    return bare.waits(room).key(place);
                }
                let shown = picture(one, &shown.image, size, &item, beside.as_deref());
                return shown.key(place);
            };
            let room = row().size(size.0, size.1).items_center().radius(6.0);
            let room = match said.laid {
                Laid::Sign => room.justify_center(),
                Laid::Middle => room.px(EDGE).justify_center(),
                Laid::Line | Laid::Under => room.px(EDGE),
            };
            let of = Of {
                source: &one.source,
                alt: &one.alt,
                item: &item,
                beside: beside.as_deref(),
                place: &place,
                tried: tried.as_ref() == Some(&place),
            };
            #[expect(clippy::cast_precision_loss, reason = "a few hundred points")]
            let within = said.reach as f32;
            let shown = bare.told(room, &said.told, of, kept.as_ref(), said.laid, within);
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
        let one = |shown: &Shown| {
            let (one, (wide, high)) = (&shown.one, shown.size);
            let size = (wide.to_bits(), high.to_bits());
            (one.source.clone(), one.link.clone(), shown.image.id(), size)
        };
        self.shown.iter().map(one).collect()
    }

    /// The same, each drawn by `draw`, which gives it a key of its own in the text, and another
    /// picture only where `of` is another.
    pub(crate) fn drawn(
        self,
        markdown: Markdown,
        of: impl Hash,
        draw: impl Fn(&Shown) -> El + 'static,
    ) -> Markdown {
        let key = (self.key(), of);
        let shown = self.shown;
        let markdown = markdown.on_inline_text(move |_, text| {
            let mut out = InlineDecorations::new();
            for mark in held::marks(text) {
                let Some(one) = shown.get(mark.number) else {
                    continue;
                };
                let size = one.size;
                let nothing = |range| {
                    let none = InlineBoxItem::replace(range, InlineBox::new(0.0, 0.0), el());
                    none.copy_replaced(false).a11y_exclude_replaced(true)
                };
                let align = if size.1 > SIGN.1 {
                    InlineAlign::Baseline
                } else {
                    InlineAlign::TextCenter
                };
                let picture = draw(one);
                // Boxes of one line of words touch those of the next line.
                let apart = align == InlineAlign::TextCenter
                    && one.told.as_ref().is_some_and(|said| said.own);
                let high = if apart { size.1 + GAP } else { size.1 };
                // The same holds it in every state, by a key: what stands in it, or a picture before
                // it that comes or goes, does not move it in the tree.
                let held = el().key(format!("held-{}", one.at)).size(size.0, high);
                let held = if apart { held.py(GAP / 2.0) } else { held };
                let picture = held.child(picture);
                let slot = InlineBox::new(size.0, high).align(align);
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

    fn told(failed: bool) -> Told {
        let words = match failed {
            true => "Couldn't load the image “A”: The disk of the server does not answer.",
            false => "Not connected. The image “A” loads when the connection is back.",
        };
        Told {
            words: words.to_owned(),
            failed,
            retry: failed.then_some(false),
        }
    }

    #[test]
    fn what_only_waits_keeps_the_size_of_the_picture() {
        for size in [(16.0, 16.0), (120.0, 40.0), (300.0, 48.0), (360.0, 225.0)] {
            let (box_, said) = say(told(false), Some(size), 360.0);
            assert_eq!(box_, size);
            assert!(!said.own);
        }
        let (_, said) = say(told(false), Some((16.0, 16.0)), 360.0);
        assert_eq!(said.laid, Laid::Sign);
    }

    #[test]
    fn what_failed_is_higher_only_where_its_words_need_it() {
        let size = (360.0, 225.0);
        assert_eq!(say(told(true), Some(size), 360.0).0, size);
        let ((wide, high), _) = say(told(true), Some((200.0, 30.0)), 360.0);
        assert_eq!(wide, 200.0);
        assert!(high > 30.0);
        // A sign of a few points has no room for words at all.
        let (_, said) = say(told(true), Some((16.0, 16.0)), 360.0);
        assert!(said.own);
        // In a narrow thread the words stay where they are seen.
        let (box_, said) = say(told(true), Some(size), 180.0);
        assert_eq!((box_, said.reach), (size, 180));
    }
}
