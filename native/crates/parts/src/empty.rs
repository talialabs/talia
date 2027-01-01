//! What stands where a list or a page has nothing (`components/ui/empty.tsx` and
//! `PageEmptyState.tsx`): what is not there, why, and what can be done.
//!
//! A [`notice`](Empty::notice) is for a list that is narrowed to nothing or cannot be read: a sign, a
//! title, words, buttons. A [`page`](Empty::page) is for one that has nothing yet: the ghost of its
//! rows in place of the sign, and under the words tiles that say how something gets there.
//!
//! Words wrap and nothing is cut. Without room for two beside each other the tiles stand one below
//! the other.

use rune::tok::TextStyle;
use rune::{Align, Color, El, Icon, col, el, icon, row, text};

use crate::Paint;
use crate::values::{
    CARD, EMPTY_APART, EMPTY_GAP, EMPTY_GHOST_1, EMPTY_GHOST_2, EMPTY_GHOST_3, EMPTY_HIGH,
    EMPTY_PAD, EMPTY_PAGE_GAP, EMPTY_PAGE_OVER, EMPTY_PAGE_PULL, EMPTY_PAGE_UNDER, EMPTY_PAGE_WIDE,
    EMPTY_PAGE_WORDS, EMPTY_SIGN, EMPTY_TILE_APART, EMPTY_TILE_BESIDE, EMPTY_TILE_GAP,
    EMPTY_TILE_PAD, EMPTY_TILE_SIGN, EMPTY_UNDER, EMPTY_WIDE, MEDIUM, NORMAL, TEXT_BODY,
    TEXT_LABEL, TEXT_META,
};

/// Narrower than this a tile goes to a line of its own. The web app goes by the window here
/// (`sm:grid-flow-col`), and a list can be narrow in a wide one.
const TILE_LEAST: f32 = 160.0;
/// The line around a tile.
const EDGE: f32 = 1.0;

/// How much is seen of each row of a ghost, which fades towards the title.
pub const GHOST: [f32; 3] = [EMPTY_GHOST_1, EMPTY_GHOST_2, EMPTY_GHOST_3];

fn words(paint: Paint, said: String, size: f32, weight: f32, ink: Color) -> El {
    let font = TextStyle {
        size: paint.kit.text_size(size),
        line_height: 0.0,
        weight,
        ..paint.kit.ty.ui
    };
    text(said).font(font).color(ink).wrap()
}

/// One way for something to get here, in a card of its own.
pub struct Tile {
    sign: &'static Icon,
    title: String,
    words: String,
    action: Option<El>,
}

impl Tile {
    #[must_use]
    pub fn new(sign: &'static Icon, title: impl Into<String>, words: impl Into<String>) -> Self {
        Self {
            sign,
            title: title.into(),
            words: words.into(),
            action: None,
        }
    }

    /// A button at its foot.
    #[must_use]
    pub fn action(self, action: El) -> Self {
        Self {
            action: Some(action),
            ..self
        }
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let title = words(paint, self.title, TEXT_BODY, NORMAL, paint.words);
        let head = row()
            .gap(EMPTY_TILE_BESIDE)
            .items_center()
            .child(icon(self.sign, EMPTY_TILE_SIGN).color(paint.muted))
            .child(title.min_w(0.0).shrink());
        let about = words(paint, self.words, TEXT_META, NORMAL, paint.muted);
        // Beside a higher one the button stands at the foot all the same.
        let foot = self
            .action
            .map(|action| [el().grow(1.0), row().child(action)]);
        col()
            .grow(1.0)
            .flex_basis(TILE_LEAST)
            .min_w(0.0)
            // The web app has an edge there too, which takes room and is not seen.
            .padding(EMPTY_TILE_PAD + EDGE)
            .gap(EMPTY_TILE_GAP)
            .radius(CARD)
            .border(EDGE, paint.line)
            .fill(paint.raised)
            .child(head)
            .child(about)
            .children(foot.into_iter().flatten())
    }
}

enum Kind {
    Notice(Option<&'static Icon>),
    Page(El),
}

/// It without its key. What is optional never moves what is not.
pub struct Empty {
    kind: Kind,
    title: String,
    words: Option<String>,
    actions: Option<El>,
    tiles: Option<El>,
}

impl Empty {
    fn of(kind: Kind, title: String) -> Self {
        Self {
            kind,
            title,
            words: None,
            actions: None,
            tiles: None,
        }
    }

    /// A list that is narrowed to nothing, or that cannot be read.
    #[must_use]
    pub fn notice(sign: &'static Icon, title: impl Into<String>) -> Self {
        Self::of(Kind::Notice(Some(sign)), title.into())
    }

    /// The same without a sign, as while something is on its way.
    #[must_use]
    pub fn plain(title: impl Into<String>) -> Self {
        Self::of(Kind::Notice(None), title.into())
    }

    /// A list that has nothing yet. `ghost` is the shape of its rows, each seen as [`GHOST`] says; it
    /// is only for the eye.
    #[must_use]
    pub fn page(ghost: El, title: impl Into<String>) -> Self {
        Self::of(Kind::Page(ghost), title.into())
    }

    /// Why, or what to do.
    #[must_use]
    pub fn words(self, words: impl Into<String>) -> Self {
        Self {
            words: Some(words.into()),
            ..self
        }
    }

    /// The buttons, beside each other, under this key.
    #[must_use]
    pub fn actions(mut self, key: &'static str, actions: impl IntoIterator<Item = El>) -> Self {
        let mut actions = actions.into_iter().peekable();
        self.actions = actions.peek().is_some().then(|| {
            row()
                .key(key)
                .flex_wrap()
                .max_w_full()
                .gap(EMPTY_APART)
                .justify_center()
                .children(actions)
        });
        self
    }

    /// The tiles of a page, under this key.
    #[must_use]
    pub fn tiles(mut self, key: &'static str, tiles: impl IntoIterator<Item = El>) -> Self {
        self.tiles = Some(
            row()
                .key(key)
                .flex_wrap()
                .items_stretch()
                .w_full()
                .max_w(EMPTY_PAGE_WIDE)
                .gap(EMPTY_TILE_APART)
                .children(tiles),
        );
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let page = matches!(self.kind, Kind::Page(_));
        let wide = if page { EMPTY_PAGE_WORDS } else { EMPTY_WIDE };
        let title = words(paint, self.title, TEXT_LABEL, MEDIUM, paint.words);
        let title = title.align(Align::Center).max_w(wide);
        let about = self.words.map(|said| {
            words(paint, said, TEXT_BODY, NORMAL, paint.muted)
                .align(Align::Center)
                .max_w(wide)
        });
        let said = col()
            .max_w_full()
            .items_center()
            .gap(if page { EMPTY_PAGE_UNDER } else { EMPTY_UNDER })
            .child(if page { title.role("heading") } else { title })
            .children(about);
        let whole = col().w_full().items_center();
        match self.kind {
            Kind::Notice(sign) => whole
                .justify_center()
                .min_h(EMPTY_HIGH)
                .padding(EMPTY_PAD)
                .gap(EMPTY_GAP)
                .children(sign.map(|sign| icon(sign, EMPTY_SIGN).color(paint.muted)))
                .child(said)
                .children(self.actions),
            Kind::Page(ghost) => whole
                .pt(EMPTY_PAGE_OVER)
                .pb(EMPTY_PAGE_GAP)
                .gap(EMPTY_PAGE_GAP)
                .child(
                    col()
                        .w_full()
                        .max_w(EMPTY_PAGE_WIDE)
                        .a11y_hidden()
                        .child(ghost),
                )
                .child(said)
                .children(self.actions.map(|actions| actions.mt(-EMPTY_PAGE_PULL)))
                .children(self.tiles),
        }
    }
}
