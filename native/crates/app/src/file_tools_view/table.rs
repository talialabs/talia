//! A CSV or TSV file as a table (`LargeTextViewer.tsx` and `VirtualTablePreview.tsx`): the head
//! stays at the top, the row numbers at the left, numbers stand at the right.

use std::rc::Rc;

use rune::{El, GrowthSpec, ScrollPos, TextStyle, Tx, col, el, row, text};
use talia_native_client::attached;
use talia_native_client::file_tools::table::{Kind, Table, column_label};

use crate::app::{App, Main};
use crate::broadcast_view;
use crate::diff_stat::grouped;
use crate::look::{Look, SMALL, TINY};
use crate::pane_view;

/// What scrolls the table.
pub const SCROLL: &str = "file-table";
const ROW: f32 = 29.0;
/// Columns that are measured; a wider table has one width for all.
const MEASURED: usize = 30;
/// Rows that are measured besides the head.
const SAMPLE: usize = 19;
/// The letters of a cell that are drawn: more than fit into the widest column.
const DRAWN: usize = 200;

/// What the rows are drawn from.
struct Drawn {
    table: Rc<Table>,
    widths: Vec<f32>,
    /// The columns that are drawn, and the room before them.
    first: usize,
    last: usize,
    before: f32,
    number: f32,
    total: f32,
}

#[expect(clippy::cast_precision_loss, reason = "letters of a cell")]
fn measured(table: &Table, column: usize) -> f32 {
    let mono = table.kinds[column] != Kind::Text;
    // The width of a letter at 12 points, near enough for a column.
    let letter = if mono { 7.2 } else { 6.6 };
    let head = table
        .head
        .get(column)
        .map_or(2, |cell| cell.chars().count());
    let cells = table.rows.iter().take(SAMPLE);
    let longest = cells
        .filter_map(|row| row.get(column))
        .map(|cell| cell.chars().take(DRAWN).count())
        .fold(head, usize::max);
    (longest as f32 * letter + 16.0).clamp(56.0, 320.0)
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "columns of a table"
)]
fn drawn(table: Rc<Table>, place: (usize, f32)) -> Drawn {
    let digits = (table.rows.len() + 1).to_string().len();
    let number = (4.0 + 7.0 * digits as f32).max(28.0);
    let (first_column, room) = place;
    let widths: Vec<f32> = if table.columns <= MEASURED {
        (0..table.columns)
            .map(|column| measured(&table, column))
            .collect()
    } else {
        let each = ((room - number) / 6.0).clamp(128.0, 320.0);
        vec![each; table.columns]
    };
    let (first, last) = if table.columns <= MEASURED {
        (0, table.columns)
    } else {
        let first = first_column.min(table.columns - 1);
        let across = (room.max(320.0) / widths[0]).ceil() as usize + 2;
        (first, (first + across).min(table.columns))
    };
    let before = widths.iter().take(first).sum();
    let total = number + widths.iter().sum::<f32>();
    Drawn {
        table,
        widths,
        first,
        last,
        before,
        number,
        total,
    }
}

/// One line of a cell.
fn cell(look: &Look, words: &str, width: f32, kind: Kind, role: &'static str) -> El {
    let shown: String = words
        .chars()
        .take(DRAWN)
        .map(|letter| if letter.is_control() { ' ' } else { letter })
        .collect();
    let style: TextStyle = match kind {
        Kind::Text => TINY,
        Kind::Number | Kind::Date => TINY.mono(),
    };
    let one = row()
        .role(role)
        .label(shown.clone())
        .w(width)
        .h(ROW - 1.0)
        .px(8.0)
        .items_center();
    let one = if kind == Kind::Number {
        one.justify_end()
    } else {
        one
    };
    one.child(
        text(shown)
            .font(style)
            .color(look.text)
            .truncate()
            .min_w(0.0),
    )
}

/// The number at the left, which stays while the table is scrolled sideways.
fn number(look: &Look, words: &str, width: f32) -> El {
    row()
        .key("number")
        .role("rowheader")
        .label(words)
        .sticky_left(0.0)
        .fill(look.panel)
        .w(width)
        .h(ROW - 1.0)
        .pr(4.0)
        .items_center()
        .justify_end()
        .child(text(words).font(TINY.mono()).color(look.muted))
}

fn head(look: &Look, drawn: &Drawn) -> El {
    let table = &drawn.table;
    let cells = (drawn.first..drawn.last).map(|column| {
        let name = table.head.get(column).cloned();
        let name = name.unwrap_or_else(|| column_label(column));
        cell(
            look,
            &name,
            drawn.widths[column],
            table.kinds[column],
            "columnheader",
        )
        .key(format!("h{column}"))
        .help(name.chars().take(DRAWN).collect::<String>())
    });
    row()
        .key("table-head")
        .role("row")
        .sticky_top(0.0)
        .fill(look.raised)
        .h(ROW)
        .w(drawn.total)
        .child(number(look, "", drawn.number).fill(look.raised))
        .child(el().key("before").w(drawn.before))
        .children(cells)
}

fn line(look: &Look, drawn: &Drawn, index: usize) -> El {
    let table = &drawn.table;
    let cells = table.rows.get(index);
    let filled = (drawn.first..drawn.last).map(|column| {
        let words = cells
            .and_then(|row| row.get(column))
            .map_or("", String::as_str);
        cell(
            look,
            words,
            drawn.widths[column],
            table.kinds[column],
            "cell",
        )
        .key(format!("c{column}"))
    });
    let cells = row()
        .key("cells")
        .h(ROW - 1.0)
        .child(number(look, &(index + 1).to_string(), drawn.number))
        .child(el().key("before").w(drawn.before))
        .children(filled);
    col()
        .role("row")
        .w(drawn.total)
        .child(cells)
        .child(el().key("line").h(1.0).w(drawn.total).fill(look.line))
}

fn note(look: &Look, key: &'static str, words: &str) -> El {
    col()
        .key(key)
        .role("status")
        .px(12.0)
        .py(4.0)
        .child(text(words).font(TINY).color(look.muted).wrap())
}

/// The count of rows, with the rest about the file in its tooltip.
fn foot(look: &Look, table: &Table, size: Option<usize>) -> El {
    let count = |number: usize, what: &str| {
        let plural = if number == 1 { "" } else { "s" };
        format!("{} {what}{plural}", grouped(number as u64))
    };
    let separated = match table.delimiter {
        '\t' => "Tab separated",
        _ => "Comma separated",
    };
    let mut more = vec![count(table.columns, "column"), separated.to_owned()];
    more.extend(size.map(|size| attached::bytes(size as u64)));
    row()
        .key("table-foot")
        .h(24.0)
        .px(16.0)
        .items_center()
        .child(
            text(count(table.rows.len(), "row"))
                .font(TINY)
                .color(look.muted)
                .help(more.join("\n")),
        )
}

/// The table of the file, of which `words` is all when `complete`.
pub(crate) fn view(
    app: &App,
    main: &Main,
    path: &str,
    words: &str,
    complete: bool,
    dark: bool,
) -> El {
    let look = app.look(dark);
    let cut = (!complete).then(|| {
        note(
            look,
            "cut",
            "The file is large. Only its beginning is shown.",
        )
    });
    let Some(table) = main.file_table(path, words, complete) else {
        return col().key("table").grow(1.0).min_h(0.0).children(cut).child(
            col()
                .grow(1.0)
                .center()
                .child(text("This file is empty.").font(SMALL).color(look.muted)),
        );
    };
    let wide = table.columns_left_out.then(|| {
        note(
            look,
            "wide",
            "Showing the first 1,024 columns. Source and Save retain every column.",
        )
    });
    let size = complete.then_some(words.len());
    let drawn = Rc::new(drawn(table, main.table_place()));
    let rows = Rc::clone(&drawn);
    let width = drawn.widths.first().copied().unwrap_or(1.0);
    let columns = drawn.table.columns;
    let body = col()
        .key("table-rows")
        .w(drawn.total)
        .growth(GrowthSpec::default())
        .virtual_rows(
            drawn.table.rows.len(),
            ROW,
            |_: &App, index| index.to_string().into(),
            broadcast_view::rows(move |app: &App, index| line(app.look(dark), &rows, index)),
        );
    let pane = main.pane();
    let scrolled = col()
        .key(SCROLL)
        .grow(1.0)
        .min_h(0.0)
        .mx(16.0)
        .scroll_xy()
        .on_layout(|app: &mut App, [_, _, width, _]| {
            if let Some(main) = app.main_mut() {
                main.table_room(width);
            }
        })
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            // Only a wide table draws the columns that are in sight.
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "columns of a table"
            )]
            let first = (at.offset[0].max(0.0) / width).floor() as usize;
            // The walk that gives handlers their pane does not reach this one.
            let changed = columns > MEASURED
                && pane_view::act_in(app, pane, |app| {
                    { app.main_mut() }.is_some_and(|main| main.table_scrolled(first))
                });
            if !changed {
                tx.live_only();
            }
        })
        .child(
            col()
                .key("grid")
                .role("table")
                .label(path)
                .w(drawn.total)
                .child(head(look, &drawn))
                .child(body),
        );
    col()
        .key("table")
        .grow(1.0)
        .min_h(0.0)
        .children(wide)
        .children(cut)
        .child(scrolled)
        .child(foot(look, &drawn.table, size))
}
