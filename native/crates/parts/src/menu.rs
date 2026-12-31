//! A menu (`components/ui/menu.tsx`): a panel of rows that floats beside what opened it. It pushes
//! nothing, stays inside the window and scrolls where that has no room for it. As in the web app it
//! is there at once and gone at once.
//!
//! The keys are Rune's for a group with the role `menu`: the arrows go round, Home and End, the
//! first letters of a row, Return and Space. The pointer and the keys share one mark: a pointer that
//! moves takes the keyboard along. What closes the menu, and where the keyboard goes then, is its
//! place's to say; so is what a press of a row does.
//!
//! The keys begin at the row that is chosen, which is in sight as the menu opens, or else at the
//! first that is not off: there `Tx::focus_next_in` leads. A menu that Up opens begins at [`UP`].

use rune::tok::TextStyle;
use rune::{Color, El, Icon, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};

use crate::Paint;
use crate::popover::{At, EDGE, still};
use crate::values::{
    CONTROL, CONTROL_HIGH, DIMMED, MENU_GAP, MENU_HEAD_TEXT, MENU_ICON, MENU_ICON_SEEN,
    MENU_KEYS_APART, MENU_PAD, MENU_ROW_HIGH, MENU_ROW_PAD, MENU_RULE_HIGH, MENU_RULE_SIDE,
    MENU_TEXT, MENU_WIDE,
};

/// The box round the row at which the keys begin when Up opens the menu: the chosen one, or else the
/// last that is not off, or the last where all are.
pub const UP: &str = "menu-up";

/// What scrolls.
const ROWS: &str = "menu-rows";

/// The panel with its rows. It has the keyboard's group, and no key, name or width yet: the least
/// one is there. `high` is the most it takes of the window, which may have less. `A` is the app's
/// state. The rows have their keys.
#[must_use]
pub fn menu<A: 'static>(paint: Paint, at: At, high: f32, rows: impl IntoIterator<Item = El>) -> El {
    let mut rows: Vec<El> = rows.into_iter().collect();
    let chosen = rows.iter().position(|row| row.cold.focus.selected);
    let usable = |row: &El| row.cold.focus.enabled && !row.cold.a11y.disabled;
    let first = chosen.or_else(|| rows.iter().position(usable));
    let first = first.and_then(|at| rows[at].key_ref().map(str::to_owned));
    let last = chosen.or_else(|| rows.iter().rposition(usable));
    if let Some(at) = last.or_else(|| rows.iter().rposition(|row| row.cold.focus.enabled)) {
        let up = std::mem::replace(&mut rows[at], el());
        rows[at] = col().key(UP).child(up);
    }
    let rows = col()
        .key(ROWS)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(MENU_PAD)
        .children(rows);
    let rows = if chosen.is_some() {
        rows.on_mount(|_: &mut A, tx: &mut Tx| tx.scroll_into_view_in(ROWS, UP))
    } else {
        rows
    };
    still::<A>(paint, at, "menu")
        .focus_group()
        .focus_group_active(first.unwrap_or_default())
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
enum Before {
    /// With a colour of its own, or that of every icon.
    Icon(&'static Icon, Option<Color>),
    /// The room of an icon.
    Room,
    Own(Box<El>),
}

/// A row, without its key and what a press does.
pub struct Row {
    words: String,
    kind: Kind,
    before: Option<Before>,
    second: Option<String>,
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
            second: None,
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
        self.before = Some(Before::Icon(glyph, None));
        self
    }

    /// The same with a colour that says something, as a label's or a state's. It stays where the
    /// row [`destroys`](Self::destroys).
    #[must_use]
    pub fn icon_in(mut self, glyph: &'static Icon, color: Color) -> Self {
        self.before = Some(Before::Icon(glyph, Some(color)));
        self
    }

    /// Anything else before the words, as a picture of a person or a project. It has its own size.
    /// Only the words are heard.
    #[must_use]
    pub fn before(mut self, own: El) -> Self {
        self.before = Some(Before::Own(Box::new(own)));
        self
    }

    /// The room of an icon, so that the words stand under those of rows that have one.
    #[must_use]
    pub fn inset(mut self) -> Self {
        self.before = Some(Before::Room);
        self
    }

    /// What it means, smaller and under the words. It takes as many lines as it needs.
    #[must_use]
    pub fn second(mut self, words: impl Into<String>) -> Self {
        self.second = Some(words.into());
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

    /// Seen dimmed, with why under the pointer. The keys go to it too, so that why is heard, as in
    /// the web app; there it does nothing. Leave what a press does off.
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
        let quiet = self.ink(paint, paint.muted);
        let two = self.second.is_some();
        let before = self.before.map(|before| match before {
            Before::Icon(glyph, own) => {
                let sign = icon(glyph, MENU_ICON)
                    .color(own.unwrap_or(quiet))
                    .opacity(MENU_ICON_SEEN);
                if two { beside_first_line(sign) } else { sign }
            }
            Before::Room => el().w(MENU_ICON),
            Before::Own(own) => own.a11y_hidden(),
        });
        // All that is seen in the row is heard.
        let ends = { self.second.iter() }.chain(&self.detail).chain(&self.keys);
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
                let tick = el().w(MENU_ICON).children(tick);
                line.role("menuitemcheckbox").checked(on).child(if two {
                    beside_first_line(tick)
                } else {
                    tick
                })
            }
            Kind::Choice(on) => {
                // Where the keys begin.
                let line = line.role("menuitemradio").checked(on).focus_selected(on);
                if on { line.fill(over) } else { line }
            }
        };
        let words = text(self.words.clone())
            .key(WORDS)
            .font(font(paint, MENU_TEXT, 400.0))
            .color(ink)
            .truncate()
            .min_w(0.0);
        let words = match self.second {
            None => words.grow(1.0),
            Some(second) => {
                let second = text(second).font(font(paint, MENU_HEAD_TEXT, 400.0));
                let lines = col().key(LINES).min_w(0.0).grow(1.0).child(words);
                lines.child(second.color(paint.muted).wrap())
            }
        };
        let line = line
            .children(before)
            .child(words)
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
        // Words that are cut stand whole under the pointer.
        let cut = if two {
            format!("{LINES}/{WORDS}")
        } else {
            WORDS.to_owned()
        };
        let line = line
            .help_when_descendant_truncated(cut, self.words, self.off.as_deref())
            .focusable(true);
        if self.off.is_some() {
            // The mark of the keys alone: a pointer passes it by. Return ends here, and does not go
            // on to what is behind the menu.
            return line
                .aria_disabled(true)
                .focus_fill(over)
                .on_key_any(|event: &KeyEvent, _: &mut Tx| presses(event))
                .opacity(DIMMED);
        }
        // The mark is laid over the ground of a chosen row, which shall then be that of both.
        let mark = if self.kind == Kind::Choice(true) {
            paint.words.alpha((held.a - over.a) / (1.0 - over.a))
        } else {
            over
        };
        line.focus_highlight(mark)
    }
}

/// What presses a row.
fn presses(event: &KeyEvent) -> bool {
    let mods = event.mods;
    let plain = !(mods.cmd || mods.ctrl || mods.alt || mods.logo);
    plain
        && match &event.key {
            Key::Enter => true,
            Key::Text(typed) => typed == " ",
            _ => false,
        }
}

/// The keys of a row's words, and of the box round them where it has a second line.
const WORDS: &str = "menu-words";
const LINES: &str = "menu-lines";

/// A sign beside the first of two lines, as high as it stands in a row of one.
fn beside_first_line(sign: El) -> El {
    sign.self_start()
        .mt((CONTROL_HIGH - MENU_ICON) / 2.0 - MENU_ROW_HIGH)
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
