//! A menu (`components/ui/menu.tsx`): a panel of rows that floats beside what opened it. It pushes
//! nothing, stays inside the window and scrolls where that has no room for it. As in the web app it
//! is there at once and gone at once.
//!
//! The keys are Rune's for a group with the role `menu`: the arrows go round, Home and End, the
//! first letters of a row, Return and Space. The pointer and the keys share one mark: a pointer that
//! moves takes the keyboard along. What closes the menu, and where the keyboard goes then, is its
//! place's to say; so is what a press of a row does.

use rune::tok::TextStyle;
use rune::{Color, El, Icon, ScrollSpec, col, el, icon, row, text};

use crate::Paint;
use crate::popover::{At, EDGE, still};
use crate::values::{
    CONTROL, CONTROL_HIGH, DIMMED, MENU_GAP, MENU_HEAD_TEXT, MENU_ICON, MENU_ICON_SEEN,
    MENU_KEYS_APART, MENU_PAD, MENU_ROW_HIGH, MENU_ROW_PAD, MENU_RULE_HIGH, MENU_RULE_SIDE,
    MENU_TEXT, MENU_WIDE,
};

/// The panel with its rows. It has the keyboard's group, and no key, name or width yet: the least
/// one is there. `high` is the most it takes of the window, which may have less. `A` is the app's
/// state.
#[must_use]
pub fn menu<A: 'static>(paint: Paint, at: At, high: f32, rows: impl IntoIterator<Item = El>) -> El {
    let rows = col()
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(MENU_PAD)
        .children(rows);
    still::<A>(paint, at, "menu")
        .focus_group()
        .min_w(MENU_WIDE)
        .max_h(high)
        // In the web app the line takes room of its own.
        .padding(EDGE)
        .child(rows)
}

/// What a row is, beside its words.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Kind {
    #[default]
    Action,
    /// On or off by itself: a tick, and its room where there is none.
    Check(bool),
    /// One of several: the chosen one lies on a ground.
    Choice(bool),
}

/// What stands before a row's words.
#[derive(Clone, Copy)]
enum Before {
    Icon(&'static Icon),
    /// The room of an icon.
    Room,
}

/// A row, without its key and what a press does.
pub struct Row {
    words: String,
    kind: Kind,
    before: Option<Before>,
    detail: Option<String>,
    keys: Option<String>,
    destroys: bool,
    off: Option<String>,
}

impl Row {
    /// One that does something.
    #[must_use]
    pub fn new(words: impl Into<String>) -> Self {
        Self {
            words: words.into(),
            kind: Kind::Action,
            before: None,
            detail: None,
            keys: None,
            destroys: false,
            off: None,
        }
    }

    /// One that is on or off by itself (`MenuCheckboxItem`).
    #[must_use]
    pub fn check(words: impl Into<String>, on: bool) -> Self {
        Self {
            kind: Kind::Check(on),
            ..Self::new(words)
        }
    }

    /// One of several of which one is chosen (`MenuRadioItem`).
    #[must_use]
    pub fn choice(words: impl Into<String>, on: bool) -> Self {
        Self {
            kind: Kind::Choice(on),
            ..Self::new(words)
        }
    }

    /// Before the words.
    #[must_use]
    pub fn icon(mut self, glyph: &'static Icon) -> Self {
        self.before = Some(Before::Icon(glyph));
        self
    }

    /// The room of an icon, so that the words stand under those of rows that have one.
    #[must_use]
    pub fn inset(mut self) -> Self {
        self.before = Some(Before::Room);
        self
    }

    /// A value at the end, as the time that a snooze ends (`MenuItemDetail`).
    #[must_use]
    pub fn detail(mut self, words: impl Into<String>) -> Self {
        self.detail = Some(words.into());
        self
    }

    /// The keys that do the same, at the end (`MenuShortcut`). The place listens for them itself.
    #[must_use]
    pub fn keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    /// It takes something away: its words and its icon are red.
    #[must_use]
    pub fn destroys(mut self) -> Self {
        self.destroys = true;
        self
    }

    /// Seen dimmed, with why under the pointer. The keys pass it by. Leave what a press does off.
    #[must_use]
    pub fn off(mut self, why: impl Into<String>) -> Self {
        self.off = Some(why.into());
        self
    }

    fn ink(&self, paint: Paint, usual: Color) -> Color {
        if self.destroys {
            paint.kit.c.danger.fg
        } else {
            usual
        }
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let ink = self.ink(paint, paint.words);
        let [over, held] = paint.grounds();
        let before = self.before.map(|before| match before {
            Before::Icon(glyph) => icon(glyph, MENU_ICON)
                .color(self.ink(paint, paint.muted))
                .opacity(MENU_ICON_SEEN),
            Before::Room => el().w(MENU_ICON),
        });
        // All that is seen in the row is heard.
        let ends = self.detail.iter().chain(&self.keys);
        let said = ends.fold(self.words.clone(), |said, end| format!("{said}, {end}"));
        let line = row()
            .label(said)
            .min_h(CONTROL_HIGH)
            .px(MENU_ROW_PAD)
            .py(MENU_ROW_HIGH)
            .gap(MENU_GAP)
            .radius(CONTROL)
            .items_center();
        let line = match self.kind {
            Kind::Action => line.role("menuitem"),
            Kind::Check(on) => {
                let tick = on.then(|| icon(&TICK, MENU_ICON).color(paint.words));
                line.role("menuitemcheckbox")
                    .checked(on)
                    .child(el().w(MENU_ICON).children(tick))
            }
            Kind::Choice(on) => {
                let line = line.role("menuitemradio").checked(on);
                if on { line.fill(over) } else { line }
            }
        };
        let words = text(self.words)
            .font(font(paint, MENU_TEXT, 400.0))
            .color(ink);
        let line = line
            .children(before)
            .child(words.truncate().min_w(0.0).grow(1.0))
            .children(self.detail.map(|detail| {
                let detail = text(detail).font(font(paint, MENU_TEXT, 400.0));
                // Twice as far from the words as an icon is.
                detail.color(paint.muted).nowrap().pl(2.0 * MENU_ROW_PAD)
            }))
            .children(self.keys.map(|keys| {
                let font = font(paint, MENU_HEAD_TEXT, 500.0);
                let keys = text(keys).font(TextStyle {
                    tracking: MENU_KEYS_APART * font.size,
                    ..font
                });
                keys.color(paint.muted).nowrap()
            }));
        if let Some(why) = self.off {
            return line.aria_disabled(true).help(why).opacity(DIMMED);
        }
        // The mark is laid over the ground of a chosen row, which shall then be that of both.
        let mark = if self.kind == Kind::Choice(true) {
            paint.words.alpha((held.a - over.a) / (1.0 - over.a))
        } else {
            over
        };
        line.focusable(true).focus_highlight(mark)
    }
}

/// Words over a group of rows (`MenuGroupLabel`).
#[must_use]
pub fn heading(paint: Paint, words: impl Into<String>) -> El {
    let words = text(words.into()).font(font(paint, MENU_HEAD_TEXT, 500.0));
    // As high as a row: the web's padding and line together.
    row()
        .h(CONTROL_HIGH)
        .px(MENU_ROW_PAD)
        .items_center()
        .child(words.color(paint.muted).truncate().min_w(0.0))
}

/// The line between two groups (`MenuSeparator`).
#[must_use]
pub fn separator(paint: Paint) -> El {
    el().h(1.0)
        .mx(MENU_RULE_SIDE)
        .my(MENU_RULE_HIGH)
        .fill(paint.line)
}

pub(crate) fn font(paint: Paint, size: f32, weight: f32) -> TextStyle {
    TextStyle {
        size: paint.kit.text_size(size),
        weight,
        line_height: 0.0,
        ..paint.kit.ty.ui_medium
    }
}

/// The tick of a row (`MenuCheckboxItem`).
static TICK: Icon = Icon {
    name: "parts-menu-tick",
    view: 24.0,
    body: r#"<path d="M5.252 12.7 10.2 18.63 18.748 5.37" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
