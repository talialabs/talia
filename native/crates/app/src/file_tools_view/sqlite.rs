//! A SQLite database in the File tab (the table view of `BinaryViewer.tsx`): a table of it, fifty
//! rows at a time.

use std::sync::Arc;

use rune::{El, col, el, row, text};
use rune_kit::{Menu, MenuItem};
use talia_native_client::attached::bytes;
use talia_native_client::file_tools::sqlite::{PAGE, Page, Table, View};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use crate::app::file_tools::Key;
use crate::app::file_tools::sqlite::Shown;
use crate::app::{App, Main};
use crate::diff_stat::grouped;
use crate::look::{Look, SMALL, TINY};
use crate::{icons, pane_view};

/// The widths of a column, and how wide a letter is taken to be.
const NARROWEST: f32 = 128.0;
const WIDEST: f32 = 320.0;
const LETTER: f32 = 6.6;
/// The letters of a table's name that are drawn.
const NAME: usize = 120;

/// The database of `key`: a folder and a path in it, or `("", id)` for a file of a message.
pub(crate) fn view(app: &App, main: &Main, key: &Key, dark: bool) -> El {
    let look = app.look(dark);
    match main.sqlite_shown(key) {
        Shown::Loading => said("sqlite-said", look, "Loading...".to_owned()),
        Shown::Failed(why) => {
            let of = key.clone();
            let again = Button::new("Try again")
                .variant(Variant::Outline)
                .size(Size::Xs)
                .build(look.paint())
                .key("sqlite-again")
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.sqlite_again(&of);
                    }
                });
            said("sqlite-said", look, why.to_owned()).child(row().pt(8.0).child(again))
        }
        Shown::Refused { why, anyway } => {
            let refused = said("sqlite-said", look, why.to_string());
            if !anyway {
                return refused;
            }
            let of = key.clone();
            let load = Button::new("Load anyway")
                .variant(Variant::Outline)
                .size(Size::Xs)
                .build(look.paint())
                .key("sqlite-anyway")
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.sqlite_anyway(&of);
                    }
                });
            refused.child(row().pt(8.0).child(load))
        }
        Shown::Open { view, picking } => opened(look, main, key, &view, picking),
    }
}

fn said(key: &'static str, look: &Look, words: String) -> El {
    col()
        .key(key)
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn counted(count: u64) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{} row{plural}", grouped(count))
}

/// A table's name, and its rows where they are counted.
fn named(table: &Table) -> String {
    let name: String = table.name.chars().take(NAME).collect();
    match table.count {
        Some(count) => format!("{name} ({})", counted(count)),
        None => name,
    }
}

/// The rows and columns of the table that is shown, and the size of the file.
fn counts(table: &Table, read: Option<&Arc<Page>>, size: u64) -> String {
    let columns = match read.map(|read| read.columns.len()) {
        Some(1) => "1 column".to_owned(),
        Some(count) => format!("{count} columns"),
        None => "\u{2026} columns".to_owned(),
    };
    let rows = table.count.map(counted);
    let words = [rows, Some(columns), Some(bytes(size))];
    words
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

fn opened(look: &Look, main: &Main, key: &Key, view: &View, picking: bool) -> El {
    let tables = match &view.tables {
        None => return said("sqlite-said", look, "Loading...".to_owned()),
        Some(Err(refused)) => return said("sqlite-said", look, refused.to_string()),
        Some(Ok(tables)) => tables,
    };
    let (at, page) = view.shown;
    let Some(table) = tables.get(at) else {
        let none = "This database has no readable tables.".to_owned();
        return said("sqlite-said", look, none);
    };
    let read = view.page.as_ref().and_then(|page| page.as_ref().ok());
    let mut note = "Read-only. Up to 50 columns and 1,024 characters per cell. Blob contents are \
                    omitted."
        .to_owned();
    if view.wal {
        note.push_str(" Changes still in the -wal file are not shown.");
    }
    let body = match &view.page {
        None => said("sqlite-said", look, "Loading...".to_owned()),
        Some(Err(refused)) => said("sqlite-said", look, refused.to_string()),
        Some(Ok(read)) if read.rows.is_empty() => {
            said("sqlite-said", look, "This table is empty.".to_owned())
        }
        Some(Ok(read)) => rows(look, main, at, page, read),
    };
    // Where the list of the tables is drawn when it is open.
    let mut layer = Vec::new();
    let head = head(
        look, main, key, tables, table, view, read, picking, &mut layer,
    );
    let counts = counts(table, read, view.size);
    col()
        .key("sqlite")
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .child(el().key("sqlite-head-line").h(1.0).fill(look.line))
        .child(
            col()
                .key("sqlite-counts")
                .role("status")
                .px(12.0)
                .py(6.0)
                .child(text(counts).font(TINY).color(look.muted).wrap()),
        )
        .child(el().key("sqlite-counts-line").h(1.0).fill(look.line))
        .child(
            col()
                .key("sqlite-note")
                .role("status")
                .px(12.0)
                .py(6.0)
                .child(text(note).font(TINY).color(look.muted).wrap()),
        )
        .child(el().key("sqlite-line").h(1.0).fill(look.line))
        .child(body)
        .children(layer)
}

/// The list of the tables, and the way to the other pages.
#[expect(clippy::too_many_arguments, reason = "what the head says")]
fn head(
    look: &Look,
    main: &Main,
    key: &Key,
    tables: &Arc<Vec<Table>>,
    table: &Table,
    view: &View,
    read: Option<&Arc<Page>>,
    picking: bool,
    layer: &mut Vec<El>,
) -> El {
    let (at, page) = view.shown;
    let trigger = Button::new(named(table))
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .trailing(&icons::CHEVRON_DOWN)
        .build(look.paint())
        .label("Table")
        .shrink()
        .min_w(0.0);
    let (toggled, closed) = (key.clone(), key.clone());
    let mut menu = Menu::new(pane_view::way_back(main, "sqlite-tables"))
        .label("Table")
        .trigger(trigger)
        .open(picking)
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_sqlite_tables(&toggled, !picking);
            }
        })
        .on_close(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_sqlite_tables(&closed, false);
            }
        });
    for (index, one) in tables.iter().enumerate() {
        let of = key.clone();
        let item = MenuItem::new(named(one))
            .key(format!("table:{index}"))
            .radio(index == at)
            .on_select(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.show_sqlite(&of, index, 0);
                }
            });
        menu = menu.item(item);
    }
    let range = read.map(|read| {
        if read.rows.is_empty() {
            return "0 rows".to_owned();
        }
        let first = page * PAGE + 1;
        let last = page * PAGE + read.rows.len() as u64;
        let shown = format!("{}–{}", grouped(first), grouped(last));
        match table.count {
            Some(count) => format!("{shown} of {}", grouped(count)),
            None => shown,
        }
    });
    let turn =
        |id: &'static str, name: &'static str, sign: &'static rune::Icon, on: bool, to: u64| {
            let of = key.clone();
            IconButton::new(sign, name)
                .size(Square::Xs)
                .unavailable(!on)
                .build(look.paint())
                .key(id)
                .on_press(move |app: &mut App| {
                    if on && let Some(main) = app.main_mut() {
                        main.show_sqlite(&of, at, to);
                    }
                })
        };
    let more = read.is_some_and(|read| read.more);
    row()
        .key("sqlite-head")
        .h(36.0)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                // The menu puts its button into a row of its own, which has to give way too.
                .child(menu.build(&look.kit, layer).shrink().min_w(0.0)),
        )
        .child(turn(
            "sqlite-before",
            "Previous rows",
            &icons::CHEVRON_LEFT,
            page > 0,
            page.saturating_sub(1),
        ))
        .children(range.map(|range| text(range).font(TINY.mono()).color(look.text)))
        .child(turn(
            "sqlite-after",
            "Next rows",
            &icons::CHEVRON,
            more,
            page + 1,
        ))
}

#[expect(clippy::cast_precision_loss, reason = "letters of a cell")]
fn width(read: &Page, column: usize) -> f32 {
    let cells = read.rows.iter().filter_map(|row| row.get(column));
    let longest = cells
        .map(|cell| cell.chars().take(64).count())
        .fold(read.columns[column].chars().take(64).count(), usize::max);
    (longest as f32 * LETTER + 24.0).clamp(NARROWEST, WIDEST)
}

/// The rows of a page, the names of the columns over them.
fn rows(look: &Look, main: &Main, table: usize, page: u64, read: &Page) -> El {
    let widths: Vec<f32> = (0..read.columns.len())
        .map(|column| width(read, column))
        .collect();
    let total: f32 = widths.iter().sum();
    let cell = |words: &str, width: f32, role: &'static str| {
        row()
            .role(role)
            .label(words.to_owned())
            .w(width)
            .px(12.0)
            .py(5.0)
    };
    // A text is as wide as its words unless it is told to give way.
    let drawn = |words: &str| {
        let words = text(words.to_owned()).font(TINY).color(look.text);
        words.shrink().min_w(0.0)
    };
    let names = (read.columns.iter().zip(&widths).enumerate()).map(|(at, (name, width))| {
        cell(name, *width, "columnheader")
            .key(format!("h{at}"))
            .child(drawn(name).truncate())
    });
    let head = row()
        .key("sqlite-columns")
        .role("row")
        .sticky_top(0.0)
        .fill(look.raised)
        .w(total)
        .children(names);
    let lines = read.rows.iter().enumerate().map(|(index, cells)| {
        let cells = (cells.iter().zip(&widths).enumerate()).map(|(at, (words, width))| {
            cell(words, *width, "cell")
                .key(format!("c{at}"))
                .child(drawn(words).wrap_anywhere())
        });
        col()
            .key(format!("r{index}"))
            .role("row")
            .w(total)
            .child(row().key("cells").children(cells))
            .child(el().key("line").h(1.0).w(total).fill(look.line))
    });
    col()
        // Each table and page starts at its top.
        .key(pane_view::way_back(
            main,
            &format!("sqlite-rows:{table}:{page}"),
        ))
        .grow(1.0)
        .min_h(0.0)
        .scroll_xy()
        .child(
            col()
                .key("sqlite-table")
                .role("table")
                .w(total)
                .child(head)
                .children(lines),
        )
}
