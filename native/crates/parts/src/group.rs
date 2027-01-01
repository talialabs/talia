//! A group of rows on a page of the settings (`components/settings/settingsLayout.tsx`,
//! `SettingsSection`, and `SettingsGroup.tsx`): a heading, words under it, what is done with the
//! whole group at its right, and a card with the rows and a line between two of them.
//!
//! The heading begins where the card begins. Without room what is at its right goes to a next line,
//! and a long heading wraps. The rows bring their own room: [`GROUP_WIDE`](crate::values::GROUP_WIDE) at
//! the sides, [`GROUP_HIGH`](crate::values::GROUP_HIGH) over and under.

use rune::tok::TextStyle;
use rune::{El, col, row, text};

use crate::Paint;
use crate::button::{Button, Size, Variant};
use crate::values::{CARD, GROUP_GAP, GROUP_LINE, GROUP_TITLE, GROUP_UNDER, STRONG, TEXT_META};

/// The line around the card and between two rows.
const EDGE: f32 = 1.0;
/// Between a sign and the heading, and between two things at its right (`gap-2`).
const SIGN_APART: f32 = 8.0;

/// The heading alone, for a page whose list is no card.
#[must_use]
pub fn heading(paint: Paint, words: impl Into<String>) -> El {
    let kit = paint.kit;
    let font = TextStyle {
        size: kit.text_size(GROUP_TITLE),
        line_height: kit.text_size(GROUP_LINE),
        weight: STRONG,
        ..kit.ty.ui_medium
    };
    let words = text(words.into())
        .role("heading")
        .font(font)
        .color(paint.muted)
        .min_w(0.0)
        .shrink()
        .wrap();
    row().min_w(0.0).shrink().items_center().child(words)
}

/// The card: rows with a line between two. An app that dresses its cards does so on what this gives.
#[must_use]
pub fn card(paint: Paint, rows: impl IntoIterator<Item = El>) -> El {
    let rows = rows.into_iter().enumerate().map(|(at, one)| {
        if at == 0 {
            one
        } else {
            one.border_sides([EDGE, 0.0, 0.0, 0.0], paint.line)
        }
    });
    col()
        .radius(CARD)
        .border(EDGE, paint.line)
        .fill(paint.raised)
        .children(rows)
}

/// What can be done with a row, or with the whole group beside its heading: grey, in one size. Every
/// page of the settings takes this, so that they look the same. What takes something away at once says
/// [`Variant::DestructiveOutline`] on it. A sign alone is only for editing and deleting beside a switch.
#[must_use]
pub fn row_action(words: impl Into<String>) -> Button {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
}

/// A group without its key. What is optional never moves what is not: the heading, what is at its
/// right and the card keep their places in the tree.
pub struct Group {
    title: String,
    sign: Option<El>,
    words: Vec<El>,
    actions: Vec<El>,
    card: El,
}

impl Group {
    /// `card` is that of [`card`], or whatever else the group has in its place.
    #[must_use]
    pub fn new(title: impl Into<String>, card: El) -> Self {
        Self {
            title: title.into(),
            sign: None,
            words: Vec::new(),
            actions: Vec::new(),
            card,
        }
    }

    /// Before the heading.
    #[must_use]
    pub fn sign(mut self, sign: El) -> Self {
        self.sign = Some(sign);
        self
    }

    /// Under the heading, muted: what the group is for, when its rows do not say.
    #[must_use]
    pub fn words(self, paint: Paint, words: impl Into<String>) -> Self {
        let kit = paint.kit;
        let font = TextStyle {
            size: kit.text_size(TEXT_META),
            line_height: 0.0,
            ..kit.ty.ui
        };
        let words = text(words.into()).font(font).color(paint.muted).wrap();
        self.note(Some(words))
    }

    /// Something else between the heading and the card, as a warning.
    #[must_use]
    pub fn note(mut self, notes: impl IntoIterator<Item = El>) -> Self {
        self.words.extend(notes);
        self
    }

    /// At the right of the heading.
    #[must_use]
    pub fn actions(mut self, actions: impl IntoIterator<Item = El>) -> Self {
        self.actions.extend(actions);
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        // Rune narrows nothing that does not say so.
        let title = row()
            .min_w(0.0)
            .shrink()
            .gap(SIGN_APART)
            .items_center()
            .children(self.sign)
            .child(heading(paint, self.title));
        let actions = (!self.actions.is_empty()).then(|| {
            row()
                .key("group-actions")
                .flex_wrap()
                .max_w_full()
                .shrink()
                .gap(SIGN_APART)
                .items_center()
                .children(self.actions)
        });
        let line = row()
            .flex_wrap()
            .gap(SIGN_APART)
            .items_center()
            .justify_between()
            .child(title)
            .children(actions);
        let head = col().gap(GROUP_UNDER).child(line).children(self.words);
        col().gap(GROUP_GAP).child(head).child(self.card)
    }
}
