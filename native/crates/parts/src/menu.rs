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
//! first that is not off: [`DOWN`]. A menu that Up opens begins at [`UP`].
//!
//! Rows may come, go and change while the menu is open. Rune holds the keyboard by the path of what
//! has it, so nothing here puts a box round a row for what that row is just now. Where the row with
//! the keyboard goes, the keyboard rests in the menu on no row, and the arrows begin anew.

use std::cell::Cell;
use std::rc::Rc;

use rune::tok::TextStyle;
use rune::{Align, Color, El, Icon, Key, KeyEvent, ScrollSpec, Tx, col, el, icon, row, text};
use rune_kit::{MenuMetrics, PopupRowMetrics};

use crate::Paint;
use crate::popover::{At, EDGE, still};
use crate::values::{
    CARD, CONTROL, CONTROL_HIGH, DIMMED, MENU_GAP, MENU_HEAD_TEXT, MENU_ICON, MENU_ICON_SEEN,
    MENU_KEYS_APART, MENU_LEADS_PULL, MENU_PAD, MENU_ROW_HIGH, MENU_ROW_PAD, MENU_RULE_HIGH,
    MENU_RULE_SIDE, MENU_TEXT, MENU_WIDE, RING,
};

/// Where the keys begin when Up opens the menu. It hands the keyboard on to the chosen row, or else to
/// the last that is not off, or to the last where all are.
pub const UP: &str = "menu-up";

/// The same where anything else opens it, or a row puts another list in the place of its own: the
/// chosen row, or else the first that is not off, or the first where all are.
pub const DOWN: &str = "menu-down";

/// Where the keyboard rests when its row has gone, or while there are no rows. It is the one of the
/// three where a person can be, so a screen reader finds it, with a name.
const ANEW: &str = "menu-anew";

/// What gives rune-kit's own menus, those of a right press, this look: for `menu` and `popup_row` of
/// `Kit::metrics`, where the app makes its look. Their rows, keys and submenus stay the kit's.
#[must_use]
pub fn metrics(paint: Paint) -> (MenuMetrics, PopupRowMetrics) {
    let menu = MenuMetrics {
        // The kit draws the line over this room, here it has its own.
        padding: EDGE + MENU_PAD,
        separator_above: MENU_RULE_HIGH,
        separator_below: MENU_RULE_HIGH,
        separator_inset: Some(MENU_RULE_SIDE),
        border_width: EDGE,
        border_color: Some(paint.line),
        fill: Some(paint.raised),
        radius: Some(CARD),
        shadow: Some(paint.float()),
        row_padding: Some(MENU_ROW_PAD),
        icon: Some((MENU_ICON, paint.muted.alpha(MENU_ICON_SEEN))),
        ..MenuMetrics::kit(paint.kit)
    };
    let row = PopupRowMetrics {
        height: CONTROL_HIGH,
        radius: CONTROL,
        ..PopupRowMetrics::kit(paint.kit)
    };
    (menu, row)
}

/// The box of the rows, which scrolls in a menu that floats.
const ROWS: &str = "menu-rows";

/// The panel with its rows. It has the keyboard's group, and no key, name or width yet: the least
/// one is there. `high` is the most it takes of the window, which may have less. `A` is the app's
/// state. The rows have their keys; one may stand in a box with something beside it, as a link.
#[must_use]
pub fn menu<A: 'static>(paint: Paint, at: At, high: f32, rows: impl IntoIterator<Item = El>) -> El {
    // By the row and not by what scrolls: a list that takes the place of another one in the same
    // menu, or whose rows come later, has its chosen row in sight too.
    let in_sight = |row: El, key: String| {
        row.on_mount(move |_: &mut A, tx: &mut Tx| tx.scroll_into_view_in(ROWS, key.as_str()))
    };
    let (rows, first) = begun(rows, in_sight);
    let rows = rows
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .padding(MENU_PAD);
    still::<A>(paint, at, "menu")
        .focus_group()
        .focus_group_active(first)
        .min_w(MENU_WIDE)
        .max_h(high)
        // In the web app the line takes room of its own.
        .padding(EDGE)
        .child(rows)
}

/// The same rows where they do not float but lie in a card, under what opened them. There is no
/// panel, and the keyboard's group is the same. The place sets its key, its name and its room.
#[must_use]
pub fn inside(rows: impl IntoIterator<Item = El>) -> El {
    let (rows, first) = begun(rows, |row, _| row);
    col()
        .role("menu")
        .focus_group()
        .focus_group_active(first)
        .child(rows)
}

/// The box with the rows and the places [`UP`], [`DOWN`] and [`ANEW`], and the key of the row that
/// Down and Return begin at, which is empty where there is none. The chosen one goes through `chosen`, with its key.
fn begun(
    rows: impl IntoIterator<Item = El>,
    chosen: impl FnOnce(El, String) -> El,
) -> (El, String) {
    let mut rows: Vec<El> = rows.into_iter().map(rests_where_it_goes).collect();
    let on = rows.iter().position(|one| row_in(one).cold.focus.selected);
    let reached = |one: &El| row_in(one).cold.focus.enabled;
    let usable = |one: &El| reached(one) && !row_in(one).cold.a11y.disabled;
    let key = |at: Option<usize>| {
        let key = at.and_then(|at| row_in(&rows[at]).key_ref());
        key.unwrap_or_default().to_owned()
    };
    let first = on.or_else(|| rows.iter().position(usable));
    let from_top = key(first.or_else(|| rows.iter().position(reached)));
    let first = key(first);
    let last = on.or_else(|| rows.iter().rposition(usable));
    let from_end = key(last.or_else(|| rows.iter().rposition(reached)));
    if let Some(at) = on {
        let row = std::mem::replace(&mut rows[at], el());
        rows[at] = chosen(row, first.clone());
    }
    let place = |key| place(key, from_top.clone(), from_end.clone());
    let hands_on = |key, to: &String| {
        let to = to.clone();
        let place = place(key).a11y_hidden();
        place.on_focus_change_any(move |focused, tx: &mut Tx| {
            if focused {
                let to = if to.is_empty() { ANEW } else { &to };
                begins_at(to, tx.focus_visible(), tx);
            }
        })
    };
    // Rune gives the keyboard of the last row that goes to the first of them.
    let places = [
        place(ANEW).role("group").label("Menu"),
        hands_on(DOWN, &from_top),
        hands_on(UP, &from_end),
    ];
    (col().key(ROWS).children(rows).children(places), first)
}

fn begins_at(row: &str, ring: bool, tx: &mut Tx) {
    if !row.is_empty() {
        tx.focus_in(ROWS, row, ring);
        tx.scroll_into_view_in(ROWS, row);
    }
}

/// Where the keyboard can be in the menu and on no row, so that Return presses nothing: only the
/// arrows, Home and End lead on. It takes no room, no Tab and no press.
fn place(key: &'static str, from_top: String, from_end: String) -> El {
    el().key(key)
        .size(1.0, 1.0)
        .mt(-1.0)
        .focusable(true)
        .tab_index(-1)
        .focus_group_item(false)
        .focus_ring(0.0, 0.0, Color::TRANSPARENT)
        .on_key_any(move |event: &KeyEvent, tx: &mut Tx| {
            let to = match event.key {
                Key::Down | Key::Home => &from_top,
                Key::Up | Key::End => &from_end,
                _ => return false,
            };
            begins_at(to, true, tx);
            true
        })
}

/// Rune gives the keyboard of a row that goes to the next one, which may do more than that did: a
/// Return that was on its way would press it. So the keyboard rests at [`ANEW`].
fn rests_where_it_goes(row: El) -> El {
    // The frame in which the keyboard left the row, and was not sent to where a list begins. The row
    // goes in the same one if it does.
    let left = Rc::new(Cell::new(None));
    let gone = Rc::clone(&left);
    row.on_focus_within_change_any(move |within, tx: &mut Tx| {
        let sent = tx.focus_within(UP) || tx.focus_within(DOWN);
        left.set((!within && !sent).then(|| tx.frame_id()));
        tx.live_only();
    })
    .on_unmount_any(move |tx: &mut Tx| {
        // Not where the menu goes, or where the keyboard was sent out of it.
        if gone.get() == Some(tx.frame_id()) && tx.focus_within(ROWS) {
            tx.focus_in(ROWS, ANEW, tx.focus_visible());
        }
    })
}

/// The row itself, or the first in a box that holds one with something beside it.
fn row_in(one: &El) -> &El {
    let is_row = |one: &El| one.cold.focus.enabled;
    if is_row(one) {
        return one;
    }
    one.children
        .iter()
        .find(|inner| is_row(inner))
        .unwrap_or(one)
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
#[derive(Clone)]
enum Before {
    /// With a colour of its own, or that of every icon.
    Icon(&'static Icon, Option<Color>),
    /// The room of an icon.
    Room,
    Own(Box<El>),
}

/// A row, without its key and what a press does.
#[derive(Clone)]
pub struct Row {
    words: String,
    kind: Kind,
    before: Option<Before>,
    second: Option<String>,
    /// That line stays one.
    cut: bool,
    detail: Option<String>,
    keys: Option<String>,
    leads: bool,
    destroys: bool,
    ticked: bool,
    off: Option<String>,
    heard: Option<String>,
    /// Each with whether it is seen on the marked row alone.
    ends: Vec<(El, bool)>,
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
            cut: false,
            detail: None,
            keys: None,
            leads: false,
            destroys: false,
            ticked: false,
            off: None,
            heard: None,
            ends: Vec::new(),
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

    /// What stands under the words is cut where it is too long, as a path. All of it is under the
    /// pointer then. In a row of one line it is what stands at the end ([`detail`](Self::detail)), as
    /// the name of a branch: otherwise the words make room for that.
    #[must_use]
    pub fn cut(mut self) -> Self {
        self.cut = true;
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

    /// It opens another list: an arrow at its end (`MenuSubTrigger`). The place puts that list where
    /// this one is, or beside it.
    #[must_use]
    pub fn leads(mut self) -> Self {
        self.leads = true;
        self
    }

    /// It takes something away: its words and its icon are red.
    #[must_use]
    pub fn destroys(mut self) -> Self {
        self.destroys = true;
        self
    }

    /// A tick at its end where it is the chosen one (`MenuRadioItemIndicator`). One that is on by
    /// itself has its tick there too then, and not before its words: for a list whose other rows have
    /// none. It has the room of the tick when it is off too, so that the buttons before it
    /// ([`end`](Self::end)) stay where they are.
    #[must_use]
    pub fn ticked(mut self) -> Self {
        self.ticked = true;
        self
    }

    /// Anything else at its end, as a button or a sign. A button has its own name and its own press.
    #[must_use]
    pub fn end(mut self, own: El) -> Self {
        self.ends.push((own, false));
        self
    }

    /// The same, seen only while the row is marked, or the pointer or the keyboard is in it.
    #[must_use]
    pub fn end_over(mut self, own: El) -> Self {
        self.ends.push((own, true));
        self
    }

    /// What is heard after its words and not written, as what a sign at its end means.
    #[must_use]
    pub fn heard(mut self, words: impl Into<String>) -> Self {
        self.heard = Some(words.into());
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
        let off = self.off.is_some();
        let chosen = self.kind == Kind::Choice(true);
        let [over, held] = paint.grounds();
        let line = self.drawn(paint, false).focusable(true);
        if off {
            // The mark of the keys alone: a pointer passes it by. Return ends here, and does not go
            // on to what is behind the menu.
            return line
                .focus_fill(over)
                .on_key_any(|event: &KeyEvent, _: &mut Tx| presses(event));
        }
        // The mark is laid over the ground of a chosen row, which shall then be that of both.
        line.focus_highlight(if chosen {
            paint.words.alpha((held.a - over.a) / (1.0 - over.a))
        } else {
            over
        })
    }

    /// The same row in a list whose search field keeps the keyboard ([`crate::searched`]): it has
    /// the mark of the keys and of the pointer when it is `marked`.
    pub(crate) fn listed(self, paint: Paint, marked: bool) -> El {
        let chosen = self.kind == Kind::Choice(true);
        let [over, held] = paint.grounds();
        let selected = chosen || self.kind == Kind::Check(true);
        let line = self.drawn(paint, marked);
        let line = line.role("option").a11y_selected(selected);
        match (marked, chosen) {
            (true, true) => line.fill(held),
            (true, false) => line.fill(over),
            _ => line,
        }
    }

    /// The same row beside such a list, as in its foot: Tab reaches it, and a pointer leaves the
    /// keyboard in the field. A screen reader hears a button, or a checkbox when it has a tick.
    #[must_use]
    pub fn alone<S: 'static>(self, paint: Paint, press: impl Fn(&mut S, &mut Tx) + 'static) -> El {
        let [over, _] = paint.grounds();
        let role = match self.kind {
            Kind::Check(_) => "checkbox",
            Kind::Action | Kind::Choice(_) => "button",
        };
        let line = self.drawn(paint, false).focusable(true);
        let line = line.on_press(move |state: &mut S, tx: &mut Tx| press(state, tx));
        // After it: what takes a press is a button by itself.
        line.role(role)
            .press_on_return()
            .preserve_focus_on_press(true)
            .hover_fill(over)
            .focus_ring(RING, -RING, paint.ring())
    }

    /// Its words and those under them.
    pub(crate) fn said(&self) -> [&str; 2] {
        [&self.words, self.second.as_deref().unwrap_or_default()]
    }

    pub(crate) fn is_off(&self) -> bool {
        self.off.is_some()
    }

    pub(crate) fn is_chosen(&self) -> bool {
        self.kind == Kind::Choice(true)
    }

    /// What is seen and heard of it, without what the keyboard does with it.
    fn drawn(self, paint: Paint, marked: bool) -> El {
        let ink = self.ink(paint, paint.words);
        let [over, _] = paint.grounds();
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
        let ends = ends.chain(&self.heard);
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
            Kind::Check(on) if self.ticked => line.role("menuitemcheckbox").checked(on),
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
            // What stands at the end has the room that they leave.
            None if self.cut && self.detail.is_some() => words,
            None => words.grow(1.0),
            Some(second) => {
                let whole = second.clone();
                let second = text(second).font(font(paint, MENU_HEAD_TEXT, 400.0));
                let second = second.color(paint.muted);
                let lines = col().key(LINES).min_w(0.0).grow(1.0).child(words);
                lines.child(if self.cut {
                    second.truncate().min_w(0.0).help_when_truncated(whole)
                } else {
                    second.wrap()
                })
            }
        };
        let line = line
            .children(before)
            .child(words)
            .children(self.detail.map(|detail| {
                let whole = detail.clone();
                let detail = text(detail).font(font(paint, MENU_TEXT, 400.0));
                // Twice as far from the words as an icon is.
                let detail = detail.color(paint.muted).pl(2.0 * MENU_ROW_PAD);
                if self.cut && !two {
                    let detail = detail.key(DETAIL).truncate().grow(1.0).min_w(0.0);
                    detail.align(Align::End).help_when_truncated(whole)
                } else {
                    detail.nowrap()
                }
            }))
            .children(self.keys.map(|keys| {
                let font = font(paint, MENU_HEAD_TEXT, 500.0);
                let keys = text(keys).font(TextStyle {
                    tracking: MENU_KEYS_APART * font.size,
                    ..font
                });
                keys.color(paint.muted).nowrap()
            }))
            .children(self.leads.then(|| {
                icon(&LEADS, MENU_ICON)
                    .color(quiet)
                    .opacity(MENU_ICON_SEEN)
                    .mr(-MENU_LEADS_PULL)
            }));
        let line = if self.ends.is_empty() {
            line
        } else {
            let ends = self.ends.into_iter().map(|(own, over)| {
                if over && !marked {
                    crate::list::over(own)
                } else {
                    own
                }
            });
            line.hover_group()
                .child(row().items_center().children(ends))
        };
        let tick = || icon(&TICK, MENU_ICON).color(paint.words).a11y_hidden();
        let line = line.children(match self.kind {
            Kind::Choice(true) | Kind::Check(true) if self.ticked => Some(tick()),
            Kind::Check(false) if self.ticked => Some(el().w(MENU_ICON)),
            _ => None,
        });
        // Words that are cut stand whole under the pointer.
        let cut = if two {
            format!("{LINES}/{WORDS}")
        } else {
            WORDS.to_owned()
        };
        let line = line.help_when_descendant_truncated(cut, self.words, self.off.as_deref());
        if self.off.is_some() {
            line.aria_disabled(true).opacity(DIMMED)
        } else {
            line
        }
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
/// The key of what stands at the end and can be cut.
const DETAIL: &str = "menu-detail";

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

/// A line that only says something, as while the rows are on their way or why there are none. It
/// takes as many lines as it needs, and neither a press nor the keyboard.
#[must_use]
pub fn note(paint: Paint, words: impl Into<String>) -> El {
    let words = words.into();
    let said = text(words.clone()).font(font(paint, MENU_TEXT, 400.0));
    row()
        .role("menuitem")
        .aria_disabled(true)
        .label(words)
        .min_h(CONTROL_HIGH)
        .px(MENU_ROW_PAD)
        .py(MENU_ROW_HIGH)
        .items_center()
        .child(said.color(paint.muted).wrap().grow(1.0).min_w(0.0))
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

/// The arrow of a row that opens another list.
static LEADS: Icon = Icon {
    name: "parts-menu-leads",
    view: 16.0,
    body: r#"<path d="M6.25 4.25L10 8l-3.75 3.75" fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
