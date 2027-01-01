//! What the pages of issues and of pull requests have in common around their rows: the search with
//! the buttons beside it, the lists those open, and the heading of a group
//! (`WorkItemListColumn.tsx` and `WorkItemGroupHeader` in `PullRequestListGroups.tsx`, of upstream's
//! `6deba9acf3`, which is newer than the pin).

use std::rc::Rc;

use rune::{
    El, GrowthSpec, Icon, ScrollAnchor, ScrollPos, Side, TextEdit, Tx, WakeKey, col, el, icon, row,
    text,
};
use rune_kit::popover::beside_or_below;
use rune_kit::{Placement, TextInput};
use talia_native_client::time::Millis;
use talia_native_parts::button::IconButton;

use crate::app::{App, Main, reading_place};
use crate::floats::Floats as _;
use crate::icons;
use crate::issues_view::scrolls;
use crate::left::Left as _;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::{broadcast_view, list_row_view, pane_view};

/// The widest the column grows, and the room at its sides.
pub(crate) const LIST: f32 = 1000.0;
pub(crate) const SIDE: f32 = 20.0;
/// Under this width of the list the search has a line of its own, with "Refresh" at its end. From here
/// on all stands in one: the names of a view and of a host are cut there before anything wraps. (On
/// the web "Refresh" wraps with the other buttons, and can be alone in a third line.)
const ONE_LINE: f32 = 700.0;
/// From here on the buttons under the search are in one line too. In a narrower list they wrap.
const TOOLS: f32 = 380.0;
/// In one narrower than this there is room for that only without the arrows, which say that they open
/// a list.
const ARROWS: f32 = 440.0;
/// Beside the buttons the search is never narrower (`min-w-56`).
const SEARCH_MIN: f32 = 224.0;
/// Between two things of the bar.
const APART: f32 = 8.0;
/// A button whose name gives way keeps its signs and the first letters.
pub(crate) const CUT: f32 = 72.0;
/// How high they are, and how large "Refresh" is.
const HIGH: f32 = 32.0;
const AGAIN: f32 = 28.0;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// Whether the buttons over a list whose column is `column` points wide have an arrow.
pub(crate) fn arrows(column: f32) -> bool {
    !(TOOLS..ARROWS).contains(&column)
}

/// The search of a page.
pub(crate) struct Find {
    pub key: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub field: fn(&mut App) -> &mut TextEdit,
    /// Something was typed: when it is to be sent, and what wakes the app then.
    pub typed: fn(&mut Main, Millis) -> Option<Millis>,
    pub wake: WakeKey,
    /// Return sends it at once.
    pub send: fn(&mut Main),
}

impl Find {
    fn build(self, look: &Look, held: &TextEdit) -> El {
        let Self {
            typed, wake, send, ..
        } = self;
        TextInput::new(held)
            .label(self.label)
            .placeholder(self.placeholder)
            .width(None)
            .height(HIGH)
            .text_style(SMALL)
            .leading_icon(&icons::SEARCH)
            .leading_icon_size(14.0)
            .on_edit(self.field)
            .on_input_selection(move |app: &mut App, tx: &mut Tx| {
                let now = app.time();
                if let Some(main) = app.main_mut()
                    && let Some(due) = typed(main, now)
                {
                    tx.wake_at_unix_key(wake, due);
                }
            })
            .on_submit(move |app: &mut App, _: &mut Tx| act(app, send))
            .build(&look.kit)
            .key(self.key)
            .fill(look.raised)
            .radius(talia_native_parts::values::CONTROL)
    }
}

/// "Refresh": its key, its name and what it does.
pub(crate) type Again = (&'static str, &'static str, fn(&mut Main));

/// The search and the buttons over a list whose column is `column` points wide. All keep their places in
/// the tree at every width, so that the keyboard stays where it is while the window changes. For Tab
/// "Refresh" is therefore the last one in a narrow list too, where it is seen beside the search.
pub(crate) fn bar(
    look: &Look,
    column: f32,
    (find, held): (Find, &TextEdit),
    tools: impl IntoIterator<Item = El>,
    (key, name, run): Again,
) -> El {
    let wide = column.min(LIST) - 2.0 * SIDE;
    let narrow = column < ONE_LINE;
    let search = col().key("list-find").child(find.build(look, held));
    let search = if narrow {
        search.w((wide - APART - AGAIN).max(0.0))
    } else {
        search.grow(1.0).flex_basis(SEARCH_MIN).min_w(SEARCH_MIN)
    };
    let tools = row()
        .key("list-tools")
        .min_w(0.0)
        .max_w_full()
        .gap(APART)
        .items_center()
        .children(tools);
    let tools = if column < TOOLS {
        tools.flex_wrap()
    } else {
        tools.shrink()
    };
    let again = IconButton::new(&icons::RESET, name)
        .help(name)
        .build(look.paint())
        .key(key)
        .on_press(move |app: &mut App| act(app, run));
    let again = if narrow {
        again.absolute((wide - AGAIN).max(0.0), (HIGH - AGAIN) / 2.0)
    } else {
        again
    };
    let line = row()
        .w_full()
        .gap(APART)
        .items_center()
        .child(search)
        .child(tools)
        .child(again);
    let line = if narrow { line.flex_wrap() } else { line };
    col()
        .key("list-bar")
        .w_full()
        .max_w(LIST)
        .px(SIDE)
        .pt(16.0)
        .pb(12.0)
        .child(line)
}

/// The heading of a group of rows, with a line from it to the end: its sign stands over those of the
/// rows, its name over their titles. `about` is quieter: how many they are, or of whom.
pub(crate) fn heading(
    look: &Look,
    sign: &'static Icon,
    name: &str,
    about: impl IntoIterator<Item = String>,
    first: bool,
) -> El {
    let about: Vec<_> = about.into_iter().collect();
    let said = std::iter::once(name.to_owned()).chain(about.iter().cloned());
    let said = said.collect::<Vec<_>>().join(", ");
    let quiet = about.into_iter().enumerate().map(|(at, words)| {
        // What comes last is short, and whole.
        let words = text(words).font(TINY).color(look.faint);
        if at == 0 {
            words.truncate().min_w(0.0).shrink()
        } else {
            words
        }
    });
    let line = row()
        .h(HEADING)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .child(
            row()
                .w(16.0)
                .mr(4.0)
                .justify_center()
                .child(icon(sign, 13.0).color(look.muted)),
        )
        .child(text(name.to_owned()).font(TINY_MEDIUM).color(look.muted))
        .children(quiet)
        .child(el().h(1.0).min_w(8.0).grow(1.0).fill(look.line));
    col()
        .role("heading")
        .label(said)
        .pt(if first { 0.0 } else { OVER_HEADING })
        .child(line)
}

/// How high a heading is, and the room over one that is not the first.
const HEADING: f32 = 28.0;
const OVER_HEADING: f32 = 12.0;

/// Draws a part of the long column, when it comes near.
type Draw = Box<dyn Fn(&App, &Main, &Look) -> El>;

/// A part of the long column under the bar: a heading, a row, or what is between two.
pub(crate) struct Piece {
    key: String,
    /// What is thought of its height until it is laid out.
    high: f32,
    /// It is one of the rows that are counted for a screen reader.
    row: bool,
    draw: Draw,
}

impl Piece {
    pub(crate) fn new(
        key: String,
        high: f32,
        draw: impl Fn(&App, &Main, &Look) -> El + 'static,
    ) -> Self {
        Self {
            key,
            high,
            row: false,
            draw: Box::new(draw),
        }
    }

    /// A row, which has this key itself. What is around it is the item that is counted.
    pub(crate) fn row(
        key: &str,
        high: f32,
        draw: impl Fn(&App, &Main, &Look) -> El + 'static,
    ) -> Self {
        let item = move |app: &App, main: &Main, look: &Look| {
            let row = draw(app, main, look);
            col().w_full().role("listitem").child(row)
        };
        Self {
            row: true,
            ..Self::new(format!("item:{key}"), high, item)
        }
    }

    pub(crate) fn heading(
        key: String,
        first: bool,
        draw: impl Fn(&App, &Main, &Look) -> El + 'static,
    ) -> Self {
        let over = if first { 0.0 } else { OVER_HEADING };
        Self::new(key, HEADING + over, draw)
    }

    /// What is before the row of this key.
    pub(crate) fn between(key: &str, line: bool) -> Self {
        let high = list_row_view::BETWEEN;
        Self::new(format!("over:{key}"), high, move |_, _, look| {
            list_row_view::between(look, line)
        })
    }
}

/// Where in `all` this one of them is.
pub(crate) fn place_in<T>(all: &[T], one: &T) -> Option<usize> {
    all.iter().position(|other| std::ptr::eq(other, one))
}

/// The keys of a list: what scrolls, the long column in it, and how that is called.
pub(crate) struct Names {
    pub scrolls: &'static str,
    pub rows: &'static str,
    pub label: &'static str,
}

/// The key of the long column, which no other pane has.
fn rows_key(main: &Main, names: &Names) -> String {
    pane_view::way_back(main, names.rows)
}

/// What scrolls under the bar. Where it is left is kept, for when the page is opened again. A list
/// that became another one is shown from its top.
pub(crate) fn scrolling(main: &Main, names: &'static Names, parts: Vec<El>) -> El {
    let pane = main.pane();
    let rows = rows_key(main, names);
    // Another one each time the list begins anew, which takes what scrolls to its top.
    let begins = el().key(format!(
        "{}-begins:{}",
        names.rows,
        main.readings.begun(names.rows)
    ));
    let (to, kept) = (rows.clone(), main.readings.of(names.rows).is_some());
    // Always there: one that came later would run then, as if the list had just been opened.
    let begins = begins.on_mount(move |_: &mut App, tx: &mut Tx| {
        tx.live_only();
        if !kept {
            tx.scroll_to_y(to.clone(), 0.0);
        }
    });
    col()
        .key(names.scrolls)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .scroll(scrolls())
        .on_scroll_offset_state(move |_: &mut App, at: ScrollPos, tx: &mut Tx| {
            tx.live_only();
            let top = at.offset[1] < 1.0;
            let keep = move |app: &mut App, rows: Vec<ScrollAnchor>, tx: &mut Tx| {
                tx.live_only();
                // While the list is being read there are none, and its place stays kept.
                if rows.is_empty() {
                    return;
                }
                let Some(main) = app.main_with_mut(pane) else {
                    return;
                };
                if top {
                    main.readings.forget(names.rows);
                } else {
                    main.readings.keep(names.rows.to_owned(), rows);
                }
            };
            tx.read_anchors(rows.clone(), reading_place::ROWS, keep);
        })
        .child(
            col()
                .w_full()
                .max_w(LIST)
                .px(SIDE)
                .pb(24.0)
                .child(begins)
                .children(parts),
        )
}

/// The long column, the last of what scrolls. Only what is in sight or near is built, as in the
/// sidebar: each redraw of a page would otherwise build every row of it.
pub(crate) fn column(main: &Main, names: &Names, dark: bool, all: Vec<Piece>) -> El {
    let pane = main.pane();
    let key = rows_key(main, names);
    // The first that is still there of those that were in sight when the page was left.
    let left = main.readings.of(names.rows).and_then(|left| {
        let still = |one: &&ScrollAnchor| all.iter().any(|piece| piece.key == one.key);
        let one = left.iter().find(still)?;
        let place = format!("{key}/{}", one.key);
        Some(ScrollAnchor::new(place, one.local_offset))
    });
    let count = all.iter().filter(|one| one.row).count();
    let mut before = 0;
    let places: Vec<Option<usize>> = { all.iter() }
        .map(|one| {
            before += usize::from(one.row);
            one.row.then_some(before)
        })
        .collect();
    let drawn = Rc::new(all);
    let (keys, heights) = (Rc::clone(&drawn), Rc::clone(&drawn));
    let list = col().key(key).w_full();
    let list = if count > 0 {
        list.role("list").label(names.label)
    } else {
        list
    };
    // Always there, as above.
    let list = list.on_mount(move |_: &mut App, tx: &mut Tx| {
        tx.live_only();
        if let Some(left) = &left {
            tx.scroll_to_anchor(left.clone());
        }
    });
    list.growth(GrowthSpec::default())
        // At its top a list stays there, and what is new is seen.
        .scroll_anchor_off_top()
        .virtual_rows(
            keys.len(),
            list_row_view::step(list_row_view::LOW),
            move |_: &App, at| {
                let key = keys.get(at).map(|one| one.key.clone());
                key.unwrap_or_default().into()
            },
            broadcast_view::rows(move |app: &App, at| {
                pane_view::later(app, pane, |main| {
                    let one = drawn.get(at);
                    one.map_or_else(el, |one| (one.draw)(app, main, app.look(dark)))
                })
            }),
        )
        .virtual_row_estimates(move |_: &App, at| heights.get(at).map(|one| one.high))
        .virtual_row_set_pos(move |at| {
            let place = places.get(at).copied().flatten();
            place.map(|place| (place, Some(count)))
        })
}

/// How wide such a list is, and one that a line of it opens.
const WIDE: f32 = 250.0;

/// The lists that a page's buttons open: their keys, and what closes them.
pub(crate) struct Lists {
    pub key: &'static str,
    pub scrim: &'static str,
    pub close: fn(&mut Main),
}

impl Lists {
    /// A list of this key, without its place.
    pub(crate) fn list(&self, look: &Look, key: &str, label: &str, rows: Vec<El>) -> El {
        let close = self.close;
        col()
            .key(key.to_owned())
            .surface("menu")
            .focus_group()
            .label(label.to_owned())
            .w(WIDE)
            .max_h(420.0)
            .scroll(scrolls())
            .padding(4.0)
            .radius(10.0)
            .fill(look.raised)
            .border(1.0, look.edge)
            .box_shadow(look.raised_shadow)
            // A press on a row leaves the caret in the field that searches the list.
            .preserve_focus_on_press(true)
            .closes(move |app: &mut App| act(app, close))
            .children(rows)
    }

    /// The list under the button `under`, and what closes it on a press beside it.
    pub(crate) fn under(
        &self,
        look: &Look,
        main: &Main,
        under: &str,
        label: &str,
        rows: Vec<El>,
    ) -> [El; 2] {
        self.floating(look, main, under, label, rows, (WIDE, rune::Align::End))
    }

    /// The same, of this width and at this end of the button.
    pub(crate) fn floating(
        &self,
        look: &Look,
        main: &Main,
        under: &str,
        label: &str,
        rows: Vec<El>,
        (wide, align): (f32, rune::Align),
    ) -> [El; 2] {
        let close = self.close;
        let scrim = crate::floats::scrim(
            self.scrim,
            pane_view::way_back(main, under),
            move |app: &mut App| act(app, close),
        );
        let list = self.list(look, self.key, label, rows).w(wide).anchored(
            pane_view::way_back(main, under),
            Side::Bottom,
            align,
            4.0,
        );
        [scrim, list]
    }

    /// The list `key` beside the line `of` that opened it, or below that line: on a side with too
    /// little room it would lie over the lines it belongs to.
    pub(crate) fn beside(
        &self,
        look: &Look,
        main: &Main,
        key: &str,
        (of, label): (&str, &str),
        rows: Vec<El>,
    ) -> El {
        let line = pane_view::way_back(main, of);
        let (side, align) = beside_or_below(&line, WIDE, Placement::LeftStart, 6.0).split();
        self.list(look, key, label, rows).anchored_fit(
            pane_view::way_back(main, of),
            side,
            align,
            6.0,
        )
    }
}

/// A line of a list that opens another beside it, with what is chosen there. What a press does is for
/// its place to say.
pub(crate) fn opener(
    look: &Look,
    main: &Main,
    key: &str,
    (sign, words, chosen): (&'static Icon, &str, &str),
    open: bool,
) -> El {
    let line = row()
        .key(key.to_owned())
        .role("menuitem")
        .focusable(true)
        .label(format!("{words}: {chosen}"))
        .expanded(open)
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
        .child(
            text(words.to_owned())
                .font(SMALL)
                .color(look.text)
                .grow(1.0),
        )
        .child(
            text(chosen.to_owned())
                .font(TINY)
                .color(look.muted)
                .truncate()
                .max_w(120.0),
        )
        .child(icon(&icons::CHEVRON, 12.0).color(look.faint));
    let line = pane_view::opens(main, key, line);
    if open { line.fill(look.hover) } else { line }
}
