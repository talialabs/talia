//! A dialog to search in (`components/ui/command.tsx`), as the command palette and the search in all
//! files: a field, the rows under it, and a foot that says the keys. It stands in the upper part of
//! the window, so that the field stays where it is while the rows get fewer, and it is never higher
//! than the web app's: its rows scroll.
//!
//! The place keeps what is typed, asks for the rows and has the keys, since each finds its rows
//! another way. What is the same everywhere is here: the card, the field with its sign, a row and the
//! mark on it, what is said where there is none, and the foot.
//!
//! The field keeps the keyboard and tells a screen reader which row is marked. A press on a row leaves
//! the caret where it is, Escape and a press beside the card close it, and what had the keyboard before
//! has it again: that is Rune's `modal`.
//!
//! Other than on the web it is there at once and gone at once, as a menu is: one types into it right
//! after the keys that open it. It stands in a narrow window as in a wide one, where the web app
//! makes room for a phone's keyboard. And the picker of a thread is one of them: there it is a plain
//! dialog in the middle of the window, with only the field and the rows of this.

use std::borrow::Cow;

use rune::memo::window_size;
use rune::{
    AutoComplete, El, GrowthSpec, Icon, IntoPressHandler, ScrollSpec, TextEdit, TxHandler, col, el,
    icon, row, text,
};
use rune_kit::TextInput;

use crate::Paint;
use crate::keys::Keys;
use crate::menu::font;
use crate::popover::EDGE;
use crate::searched::{KIT_PAD, SIGN, typed_into};
use crate::values::{
    COMMAND_APART, COMMAND_DOWN, COMMAND_FIELD, COMMAND_FOOT_EDGE, COMMAND_FOOT_GROUND,
    COMMAND_FOOT_HIGH, COMMAND_FOOT_LINE_HIGH, COMMAND_FOOT_SIDE, COMMAND_FOOT_TEXT, COMMAND_GAP,
    COMMAND_HEAD, COMMAND_HEAD_LINE, COMMAND_HEAD_TEXT, COMMAND_HIGH, COMMAND_LEAST, COMMAND_LINE,
    COMMAND_LIST, COMMAND_LIT, COMMAND_MARGIN, COMMAND_NONE, COMMAND_OVER, COMMAND_ROW,
    COMMAND_ROW_HIGH, COMMAND_ROW_SIDE, COMMAND_SECOND, COMMAND_SECOND_LINE, COMMAND_SIDE,
    COMMAND_SIGN, COMMAND_SIGN_LEFT, COMMAND_SIGN_SEEN, COMMAND_TEXT, COMMAND_WIDE, COMMAND_WORDS,
    CONTROL, DIALOG_ROUND, DIMMED,
};

/// Between the keys at the foot that are said, and between a key and what it does.
const HINTS: f32 = 12.0;
const HINT: f32 = 4.0;

/// How high a window is before it was ever laid out.
const UNKNOWN: f32 = 800.0;

/// The whole dialog with the ground behind it.
pub struct Command {
    over: String,
    key: String,
    label: String,
    wide: f32,
    tall: bool,
    sign: Option<El>,
    field: El,
    beside: Option<El>,
    between: Option<El>,
    list: El,
    foot: Option<El>,
    close: TxHandler,
}

impl Command {
    /// `over` is the key of the ground behind it, `key` that of the card, `label` its name to a screen
    /// reader. `field` is a [`field`], `list` a [`list`]. `close` is what Escape and a press beside it
    /// do.
    #[must_use]
    pub fn new<M>(
        over: impl Into<String>,
        key: impl Into<String>,
        label: impl Into<String>,
        field: El,
        list: El,
        close: impl IntoPressHandler<M>,
    ) -> Self {
        Self {
            over: over.into(),
            key: key.into(),
            label: label.into(),
            wide: COMMAND_WIDE,
            tall: false,
            sign: None,
            field,
            beside: None,
            between: None,
            list,
            foot: None,
            close: close.into_tx_handler(),
        }
    }

    /// As wide as its place on the web, where that gives it a width of its own.
    #[must_use]
    pub fn wide(mut self, points: f32) -> Self {
        self.wide = points;
        self
    }

    /// It always has its full height: where nothing is listed before something is typed.
    #[must_use]
    pub fn tall(mut self) -> Self {
        self.tall = true;
        self
    }

    /// What stands before the field in place of the sign of a search, as a button that goes back.
    #[must_use]
    pub fn sign(mut self, sign: El) -> Self {
        self.sign = Some(sign);
        self
    }

    /// What stands at the other end of the field.
    #[must_use]
    pub fn beside(mut self, beside: El) -> Self {
        self.beside = Some(beside);
        self
    }

    /// A line between the field and the rows, as of what went wrong.
    #[must_use]
    pub fn between(mut self, line: Option<El>) -> Self {
        self.between = line;
        self
    }

    /// A [`foot`].
    #[must_use]
    pub fn foot(mut self, foot: El) -> Self {
        self.foot = Some(foot);
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let high = window_size().map_or(UNKNOWN, |(_, high)| high);
        let least = high * COMMAND_LEAST;
        let down = (high * COMMAND_DOWN).min(high - least - COMMAND_HIGH);
        let down = down.max(least);
        let most = (high - down - least).min(COMMAND_HIGH);
        let sign = self.sign.unwrap_or_else(|| {
            icon(&SIGN, COMMAND_SIGN)
                .color(paint.muted.alpha(COMMAND_SIGN_SEEN))
                .a11y_hidden()
        });
        // The field of the kit has room of its own before its words.
        let own = paint.kit.metrics.field.map_or(KIT_PAD, |one| one.padding_x);
        let words = COMMAND_WORDS - COMMAND_SIGN_LEFT - COMMAND_SIGN - own;
        let head = row()
            .key("head")
            .h(COMMAND_FIELD + 2.0 * (COMMAND_OVER + EDGE))
            .pl(COMMAND_SIDE + COMMAND_SIGN_LEFT)
            .pr(COMMAND_SIDE)
            .items_center()
            .child(
                row()
                    .key("sign")
                    .w(COMMAND_SIGN)
                    .justify_center()
                    .child(sign),
            )
            .child(self.field.ml(words).grow(1.0).min_w(0.0))
            .children(self.beside);
        let card = col()
            .key(self.key)
            .role("dialog")
            .label(self.label)
            .w(self.wide)
            .max_w_full()
            .radius(DIALOG_ROUND)
            .fill(paint.raised)
            .border(EDGE, paint.line)
            .border_layout()
            .box_shadow(paint.float())
            // A press on a row leaves the caret in the field.
            .preserve_focus_on_press(true)
            .modal_handler(true, self.close);
        let card = if self.tall {
            card.h(most)
        } else {
            card.max_h(most)
        };
        let list = self.list.shrink().min_h(0.0);
        let list = if self.tall { list.grow(1.0) } else { list };
        let card = card.child(head).children(self.between).child(list);
        col()
            .key(self.over)
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(COMMAND_MARGIN)
            .pt(down)
            .fill(paint.kit.c.scrim)
            .hit()
            .child(card.children(self.foot))
    }
}

/// What is typed into, in the look of the card's upper line. The place adds what it hears
/// (`on_edit`, `on_change`) and gives it to [`held`].
#[must_use]
pub fn field(paint: Paint, edit: &TextEdit, hint: impl Into<String>) -> TextInput {
    let hint = hint.into();
    TextInput::new(edit)
        .label(hint.clone())
        .placeholder(hint)
        .plain()
        .width(None)
        .height(COMMAND_FIELD)
        .text_style(font(paint, COMMAND_TEXT, 400.0).lh(paint.kit.text_size(COMMAND_LINE)))
        .auto_complete(AutoComplete::List)
}

/// The field as a screen reader hears it: what is typed finds what is in the [`list`] of this key.
/// Which row is marked says `active_descendant` of the field.
#[must_use]
pub fn held(field: El, list: &str) -> El {
    typed_into(field, &|field| {
        field.role("combobox").expanded(true).controls(list)
    })
}

/// What scrolls under the field: [`Row`]s and [`heading`]s, or [`nothing`]. `key` is that of what
/// scrolls. All of them are made each time: where there can be many take [`rows`].
#[must_use]
pub fn list(
    key: impl Into<String>,
    label: impl Into<String>,
    rows: impl IntoIterator<Item = El>,
) -> El {
    col()
        .key(key.into())
        .role("listbox")
        .label(label.into())
        .padding(COMMAND_LIST)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // A row that the arrows go to keeps its distance from the edge.
        .scroll_margin(COMMAND_LIST)
        .children(rows)
}

/// The same with `count` rows and headings, of which those near what is in sight are made, as the window
/// is laid out. `key_of` and `row` are asked for each by its place. The keys reach a row that is not
/// made by `scroll_into_view_in` with the key of this, and a screen reader knows how many there are only
/// from a row's `position_in_set`.
#[must_use]
pub fn rows<A: 'static>(
    key: impl Into<String>,
    label: impl Into<String>,
    count: usize,
    key_of: impl Fn(&A, usize) -> String + 'static,
    row: impl Fn(&A, usize) -> El + 'static,
) -> El {
    let all = col()
        .key("all")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            COMMAND_ROW + 2.0 * COMMAND_ROW_HIGH,
            move |app: &A, at| Cow::Owned(key_of(app, at)),
            row,
        );
    list(key, label, [all])
}

/// What some rows have in common, over them. `first`: nothing is over it.
#[must_use]
pub fn heading(paint: Paint, words: impl Into<String>, first: bool) -> El {
    let size = font(paint, COMMAND_HEAD_TEXT, 500.0).lh(paint.kit.text_size(COMMAND_HEAD_LINE));
    row()
        .px(COMMAND_ROW_SIDE)
        .py(COMMAND_HEAD)
        .mt(if first { 0.0 } else { COMMAND_APART })
        .child(text(words.into()).font(size).color(paint.muted).truncate())
}

/// What stands in place of the rows: that there are none, or that they are looked for.
#[must_use]
pub fn nothing(paint: Paint, words: impl Into<String>) -> El {
    let size = font(paint, COMMAND_TEXT, 400.0).lh(paint.kit.text_size(COMMAND_LINE));
    col()
        .role("status")
        .px(COMMAND_ROW_SIDE)
        .py(COMMAND_NONE)
        // In the middle of one that is tall.
        .grow(1.0)
        .center()
        .child(text(words.into()).font(size).color(paint.muted).wrap())
}

/// A row of the list. The place gives it its key and what a press does, and after the press
/// `role("option")`: what takes a press is a button by itself.
pub struct Row {
    label: String,
    before: Option<El>,
    words: Option<El>,
    under: Option<String>,
    ends: Vec<El>,
    marked: bool,
    off: bool,
}

impl Row {
    /// `label` is what it says, seen and heard.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            before: None,
            words: None,
            under: None,
            ends: Vec::new(),
            marked: false,
            off: false,
        }
    }

    /// The sign before its words, quiet.
    #[must_use]
    pub fn icon(self, paint: Paint, glyph: &'static Icon) -> Self {
        self.before(icon(glyph, COMMAND_SIGN).color(paint.muted))
    }

    /// What stands there with colours of its own.
    #[must_use]
    pub fn before(mut self, own: El) -> Self {
        self.before = Some(own);
        self
    }

    /// What is seen in place of the label, as with what was found in it marked. It is made with
    /// [`words`](words()).
    #[must_use]
    pub fn words(mut self, words: El) -> Self {
        self.words = Some(words);
        self
    }

    /// Under its words, smaller. Nothing where these are none.
    #[must_use]
    pub fn under(mut self, words: impl Into<String>) -> Self {
        self.under = Some(words.into()).filter(|words| !words.is_empty());
        self
    }

    /// At its end.
    #[must_use]
    pub fn end(mut self, end: El) -> Self {
        self.ends.push(end);
        self
    }

    /// Return takes it.
    #[must_use]
    pub fn marked(mut self, marked: bool) -> Self {
        self.marked = marked;
        self
    }

    /// It cannot be taken now.
    #[must_use]
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let own = self.words;
        let own = own.unwrap_or_else(|| words(paint, text(self.label.clone())));
        let first = row()
            .key("first")
            .min_h(COMMAND_ROW)
            .gap(COMMAND_GAP)
            .items_center()
            .children(self.before.map(|own| own.a11y_hidden()))
            .child(own.grow(1.0));
        let second = self.under.as_ref().map(|under| {
            let under = small(paint, under.clone()).truncate().min_w(0.0);
            row().pl(COMMAND_SIGN + COMMAND_GAP).child(under)
        });
        let said = match self.under {
            Some(under) => format!("{}, {under}", self.label),
            None => self.label,
        };
        let line = row()
            .role("option")
            .label(said)
            .a11y_selected(self.marked)
            .px(COMMAND_ROW_SIDE)
            .py(COMMAND_ROW_HIGH)
            .gap(COMMAND_GAP)
            .radius(CONTROL)
            .items_center()
            .child(
                col()
                    .key("words")
                    .grow(1.0)
                    .min_w(0.0)
                    .child(first)
                    .children(second),
            )
            .children(self.ends);
        let line = if self.marked {
            line.fill(paint.words.alpha(COMMAND_LIT))
        } else {
            line
        };
        if self.off {
            line.aria_disabled(true).opacity(DIMMED)
        } else {
            line
        }
    }
}

/// Words of a row, one line of them.
#[must_use]
pub fn words(paint: Paint, own: El) -> El {
    let size = font(paint, COMMAND_TEXT, 400.0).lh(paint.kit.text_size(COMMAND_LINE));
    own.font(size).color(paint.words).truncate().min_w(0.0)
}

/// Words at the end of a row, smaller and quiet.
#[must_use]
pub fn small(paint: Paint, words: impl Into<String>) -> El {
    quiet(paint, words, 400.0)
}

fn quiet(paint: Paint, words: impl Into<String>, weight: f32) -> El {
    let size = font(paint, COMMAND_SECOND, weight);
    let size = size.lh(paint.kit.text_size(COMMAND_SECOND_LINE));
    text(words.into()).font(size).color(paint.muted)
}

/// A key, or several, and what they do.
#[must_use]
pub fn hint(paint: Paint, keys: &[&str], does: &str) -> El {
    let size = font(paint, COMMAND_FOOT_TEXT, 500.0);
    let size = size.lh(paint.kit.text_size(COMMAND_FOOT_LINE_HIGH));
    row()
        .gap(HINT)
        .items_center()
        .child(Keys::new(keys.iter().copied()).build(paint))
        .child(text(does).font(size).color(paint.muted))
}

/// The foot: the [`hint`]s in one line, of which what has no room is left out whole, and at its other
/// end what is said aloud when it changes, as how much was found.
#[must_use]
pub fn foot(paint: Paint, hints: impl IntoIterator<Item = El>, said: Option<String>) -> El {
    let line = paint.kit.text_size(COMMAND_FOOT_LINE_HIGH);
    let hints = row()
        .key("hints")
        .grow(1.0)
        .shrink()
        .flex_basis(0.0)
        .min_w(0.0)
        .h(line)
        .gap(HINTS)
        .items_center()
        .flex_wrap()
        .clip_rounded(0.0)
        .children(hints);
    row()
        .key("foot")
        .px(COMMAND_FOOT_SIDE)
        .py(COMMAND_FOOT_HIGH)
        .gap(HINTS)
        .items_center()
        .fill(paint.words.alpha(COMMAND_FOOT_GROUND))
        .corners([0.0, 0.0, DIALOG_ROUND - EDGE, DIALOG_ROUND - EDGE])
        .border_sides([EDGE, 0.0, 0.0, 0.0], paint.words.alpha(COMMAND_FOOT_EDGE))
        .border_layout()
        .child(hints)
        .children(said.map(|words| {
            el().role("status")
                .label(words.clone())
                .child(quiet(paint, words, 500.0))
        }))
}
