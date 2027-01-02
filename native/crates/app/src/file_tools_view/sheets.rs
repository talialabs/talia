//! An Excel workbook in the File tab, as the web app's (`XlsxViewer.tsx`): the sheet as a picture
//! under the letters of its columns and beside the numbers of its rows, frozen cells that stay,
//! cells that are marked and copied, and the sheets at the bottom.

use std::sync::Arc;

use rune::{
    Color, El, Key as Pressed, KeyEvent, Phase, ScrollPos, SurfaceFit, Tx, col, el, hex, row, text,
};
use talia_native_client::file_tools::table::column_label;
use talia_native_office::sheets::{Cells, Layout};

use super::again;
use crate::app::file_tools::Key;
use crate::app::file_tools::sheets::{Drawn, HEAD, Shown, cells_in, numbers, parts, tiles_in};
use crate::app::{App, Main, PaneId};
use crate::look::{Look, SMALL, TINY};
use crate::pane_view;
use crate::pressed_words;
use crate::sheets::wire::TILE;

/// Over paper, which is white in both themes: what is marked, where the frozen cells end, and the
/// words about a part that could not be drawn.
const MARKED: &str = "#2563eb";
const EDGE: &str = "#9ca3af";
const INK: &str = "#6b6b6b";

fn colour(of: &str) -> Color {
    // Only the literals above come here.
    hex(of).unwrap_or(Color::BLACK)
}

/// The workbook of `key`: a folder and a path in it, or `("", id)` for a file of a message.
pub(crate) fn view(app: &App, main: &Main, key: &Key, dark: bool) -> El {
    let look = app.look(dark);
    match main.sheets_shown(key) {
        Shown::Loading => said(look, "Loading..."),
        Shown::Failed(told) => {
            let (of, still) = (key.clone(), key.clone());
            let press = move |main: &mut Main| main.sheets_again(&of);
            let offers = move |main: &Main| matches!(main.sheets_shown(&still), Shown::Failed(_));
            let again = again(look, &told, ("sheets-again", "workbook"), press, offers);
            said(look, &told.words).children(again)
        }
        Shown::TooLarge { anyway } => {
            let load = anyway.then(|| {
                button(
                    look,
                    "sheets-anyway",
                    "Load anyway",
                    key,
                    Main::sheets_anyway,
                )
            });
            said(look, "This workbook is too large to preview.").children(load)
        }
        Shown::Refused(why) => said(look, &why.to_string()),
        Shown::Open(drawn) => opened(look, main, key, &drawn),
    }
}

fn said(look: &Look, words: &str) -> El {
    col()
        .key("sheets-said")
        .role("status")
        .grow(1.0)
        .center()
        .px(16.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
}

fn button(
    look: &Look,
    id: &'static str,
    words: &'static str,
    key: &Key,
    press: fn(&mut Main, &Key),
) -> El {
    let of = key.clone();
    let button = pressed_words::act(words)
        .build(look.paint())
        .key(id)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main, &of);
            }
        });
    row().pt(8.0).child(button)
}

fn note(look: &Look, key: &'static str, words: &str) -> El {
    col()
        .key(key)
        .role("status")
        .px(12.0)
        .py(4.0)
        .child(text(words).font(TINY).color(look.muted).wrap())
}

fn opened(look: &Look, main: &Main, key: &Key, drawn: &Drawn) -> El {
    let body = match drawn.layout {
        None => said(look, "Loading..."),
        Some(None) => said(look, "This sheet could not be shown."),
        Some(Some(layout)) => grid(look, main, key, drawn, layout),
    };
    let is_cut = drawn.layout.flatten().is_some_and(|layout| layout.is_cut);
    let cut = is_cut.then(|| {
        let words = "Showing the first 1,024 columns. Save the file to see them all.";
        note(look, "sheets-cut", words)
    });
    let judged = drawn.is_judged.then(|| {
        let words = "Characters that cannot be seen are not marked in the cells.";
        note(look, "sheets-judged", words)
    });
    col()
        .key("sheets")
        .grow(1.0)
        .min_h(0.0)
        .children(cut)
        .children(judged)
        .child(body)
        .child(tabs(look, key, drawn))
}

/// The sheets, at the bottom as in Excel.
fn tabs(look: &Look, key: &Key, drawn: &Drawn) -> El {
    let tabs = drawn.names.iter().enumerate().map(|(index, name)| {
        let on = index == drawn.sheet;
        let of = key.clone();
        let tab = row()
            .key(format!("sheet-tab:{index}"))
            .role("tab")
            .a11y_selected(on)
            .focusable(true)
            .label(name.clone())
            .h(22.0)
            .px(8.0)
            .radius(6.0)
            .items_center()
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut().filter(|_| !on) {
                    main.show_sheet(&of, index);
                }
            })
            .child(
                text(name.clone())
                    .font(TINY)
                    .color(if on { look.text } else { look.muted }),
            );
        if on { tab.fill(look.hover) } else { tab }
    });
    row()
        .key("sheet-tabs")
        .role("tablist")
        .label("Sheets")
        .h(32.0)
        .px(8.0)
        .gap(2.0)
        .items_center()
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
        .scroll_x()
        .children(tabs)
}

/// The key of what scrolls a sheet: each one has its own place.
fn scroller(main: &Main, sheet: usize) -> String {
    pane_view::way_back(main, &format!("sheet:{sheet}"))
}

/// Does something with the sheet of the pane that is worked for, and scrolls to where that says.
fn act(app: &mut App, tx: &mut Tx, sheet: usize, what: impl FnOnce(&mut Main) -> Option<[f32; 2]>) {
    let Some(main) = app.main_mut() else { return };
    if let Some([x, y]) = what(main) {
        tx.scroll_to_instant(scroller(main, sheet), x, y);
    }
}

/// The arrows move the marking, with Shift they make it larger, with ⌘ or Ctrl they go to the end.
/// ⌘A marks all, ⌘C copies, Escape unmarks.
fn keys(app: &mut App, event: &KeyEvent, tx: &mut Tx, key: &Key, sheet: usize) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let command = event.mods.cmd || event.mods.ctrl;
    if event.mods.alt {
        return false;
    }
    let step = match &event.key {
        Pressed::Up => [-1, 0],
        Pressed::Down => [1, 0],
        Pressed::Left => [0, -1],
        Pressed::Right => [0, 1],
        Pressed::Escape => return main.unmark_sheet(key),
        Pressed::Command(letter) if command && letter.eq_ignore_ascii_case(&'a') => {
            main.mark_sheet_line(key, None, None, false);
            return true;
        }
        Pressed::Command(letter) if command && letter.eq_ignore_ascii_case(&'c') => {
            return main.copy_sheet(key);
        }
        _ => return false,
    };
    // With nothing marked they scroll.
    let Some(go) = main.step_sheet(key, step, command, event.mods.shift) else {
        return false;
    };
    act(app, tx, sheet, |_| go);
    true
}

/// The letters of a column or the number of a row; pressed it marks all of its cells.
fn head(
    look: &Look,
    key: &Key,
    (row_at, column_at): (Option<u32>, Option<u32>),
    marked: Option<Cells>,
) -> El {
    let (id, words) = match (row_at, column_at) {
        (Some(at), _) => (format!("sheet-row:{at}"), (at + 1).to_string()),
        (None, Some(at)) => (format!("sheet-column:{at}"), column_label(at as usize)),
        (None, None) => ("sheet-all".to_owned(), String::new()),
    };
    let role = match (row_at, column_at) {
        (Some(_), _) => "rowheader",
        (None, Some(_)) => "columnheader",
        (None, None) => "button",
    };
    let is_in = marked.is_some_and(|[top, left, bottom, right]| {
        row_at.is_some_and(|at| (top..=bottom).contains(&at))
            || column_at.is_some_and(|at| (left..=right).contains(&at))
    });
    let label = if words.is_empty() {
        "Select all cells".to_owned()
    } else {
        words.clone()
    };
    let of = key.clone();
    let one = row()
        .key(id)
        .role(role)
        .label(label)
        .center()
        .border_sides([0.0, 1.0, 1.0, 0.0], look.line)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let further = tx.mods().shift;
            if let Some(main) = app.main_mut() {
                main.mark_sheet_line(&of, row_at, column_at, further);
            }
        })
        .child(
            text(words)
                .font(TINY)
                .color(if is_in { look.text } else { look.muted }),
        );
    let one = if is_in { one.fill(look.hover) } else { one };
    // The corner has no words of its own.
    match (row_at, column_at) {
        (None, None) => one.help("Select all cells"),
        _ => one,
    }
}

/// The rows or columns of a part that have a head. A file may make them as small as it likes: of
/// those smaller than this only some have one, or there could be 250,000.
fn heads(edges: &[f32], from: f32, to: f32) -> Vec<usize> {
    const CLOSEST: f32 = 4.0;
    let mut last = f32::NEG_INFINITY;
    let mut heads = Vec::new();
    for at in cells_in(edges, from, to) {
        let size = edges[at + 1] - edges[at];
        if size >= CLOSEST || (size > 0.0 && edges[at] - last >= CLOSEST) {
            last = edges[at];
            heads.push(at);
        }
    }
    heads
}

/// Where a part of the sheet begins and how large it is, and whether it stays when it is scrolled
/// sideways and down.
#[derive(Clone, Copy)]
struct Part {
    from: [f32; 2],
    size: [f32; 2],
    stays: [bool; 2],
    /// What of it is drawn: left, top, right, bottom.
    seen: [f32; 4],
}

#[expect(clippy::cast_precision_loss, reason = "a place on a sheet")]
fn part(key: &Key, id: &'static str, drawn: &Drawn, layout: &Arc<Layout>, part: Part) -> El {
    let Part {
        from: [x, y],
        size: [width, height],
        stays,
        seen,
    } = part;
    let (of, sheet) = (key.clone(), drawn.sheet);
    let tiles = tiles_in(layout, seen).into_iter().filter_map(|tile| {
        let [left, top] = [0, 1].map(|side| (tile[side] * TILE[side]) as f32);
        let [wide, high] = TILE.map(|side| side as f32);
        let place = el()
            .key(format!("tile:{}:{}", tile[0], tile[1]))
            .absolute(left - x, top - y)
            .size(wide, high);
        if let Some(pixels) = drawn.tile(tile) {
            return Some(place.pixels_fit(pixels, SurfaceFit::Fill));
        }
        let words = || {
            let words = text("This part could not be drawn.");
            words.font(SMALL).color(colour(INK)).wrap()
        };
        { drawn.is_failed(tile) }.then(|| place.center().child(words()))
    });
    let marked = drawn.marked.and_then(|[top, left, bottom, right]| {
        let edge = |edges: &[f32], at: u32| edges.get(at as usize).copied();
        // Only what is seen of it: a whole column is longer than anything that is drawn.
        let left = edge(&layout.columns, left)?.max(seen[0] - 4.0);
        let top = edge(&layout.rows, top)?.max(seen[1] - 4.0);
        let right = edge(&layout.columns, right + 1)?.min(seen[2] + 4.0);
        let bottom = edge(&layout.rows, bottom + 1)?.min(seen[3] + 4.0);
        let blue = colour(MARKED);
        (right > left && bottom > top).then(|| {
            el().key("sheet-marked")
                .absolute(left - x, top - y)
                .size(right - left, bottom - top)
                .fill(blue.alpha(0.12))
                .border(1.5, blue)
        })
    });
    el().key(id)
        .size(width, height)
        .fill(Color::WHITE)
        .clip_rounded(0.0)
        .on_drag(move |app: &mut App, drag, tx: &mut Tx| {
            let is_new = drag.phase == Phase::Down && !tx.mods().shift;
            let place = [drag.x + x, drag.y + y];
            act(app, tx, sheet, |main| {
                main.mark_sheet(&of, place, stays, is_new)
            });
        })
        .children(tiles)
        .children(marked)
}

fn scrolled(app: &mut App, tx: &mut Tx, pane: PaneId, key: &Key, sheet: usize, at: &ScrollPos) {
    let changed = pane_view::act_in(app, pane, |app| {
        let mut changed = false;
        act(app, tx, sheet, |main| {
            let (go, other) = main.sheet_viewed(key, at.offset, at.max, at.viewport);
            changed = other;
            go
        });
        changed
    });
    if !changed {
        tx.live_only();
    }
}

/// The cells, with what stays at the top and at the left.
fn grid(look: &Look, main: &Main, key: &Key, drawn: &Drawn, layout: &Arc<Layout>) -> El {
    let frozen = drawn.frozen;
    let (wide, high) = (frozen.width, frozen.height);
    let last = |edges: &[f32]| edges.last().copied().unwrap_or_default();
    let (all_wide, all_high) = (last(&layout.columns), last(&layout.rows));
    let side = numbers(layout);
    let [corner, above, beside, rest] = parts(frozen, drawn.area);
    let one = |id: &'static str, from: [f32; 2], size: [f32; 2], seen: [f32; 4]| {
        let of = Part {
            from,
            size,
            stays: [from[0] < wide, from[1] < high],
            seen,
        };
        part(key, id, drawn, layout, of)
    };
    let (more_wide, more_high) = (all_wide - wide, all_high - high);
    let letters = |from: f32, to: f32, start: f32| {
        { heads(&layout.columns, from, to).into_iter() }
            .map(|at| {
                let column = u32::try_from(at).ok();
                head(look, key, (None, column), drawn.marked)
                    .absolute(layout.columns[at] - start, 0.0)
                    .size(layout.columns[at + 1] - layout.columns[at], HEAD)
            })
            .collect::<Vec<_>>()
    };
    let rows = |from: f32, to: f32, start: f32| {
        { heads(&layout.rows, from, to).into_iter() }
            .map(|at| {
                let row = u32::try_from(at).ok();
                head(look, key, (row, None), drawn.marked)
                    .absolute(0.0, layout.rows[at] - start)
                    .size(side, layout.rows[at + 1] - layout.rows[at])
            })
            .collect::<Vec<_>>()
    };
    let none = Vec::new;
    // Where the cells that stay end. It has no ground of its own: a press on it is one on the cell.
    let line = |across: bool, width: f32, height: f32| {
        let sides = if across {
            [0.0, 0.0, 1.0, 0.0]
        } else {
            [0.0, 1.0, 0.0, 0.0]
        };
        el().absolute(0.0, 0.0)
            .size(width, height)
            .border_sides(sides, colour(EDGE))
    };
    let corner = el()
        .key("sheet-corner")
        .sticky_left(0.0)
        .size(side + wide, HEAD + high)
        .fill(look.raised)
        .child(
            head(look, key, (None, None), None)
                .absolute(0.0, 0.0)
                .size(side, HEAD),
        )
        .child(
            el().absolute(side, 0.0)
                .size(wide, HEAD)
                .children(if wide > 0.0 {
                    letters(0.0, wide, 0.0)
                } else {
                    none()
                }),
        )
        .child(
            el().absolute(0.0, HEAD)
                .size(side, high)
                .children(if high > 0.0 {
                    rows(0.0, high, 0.0)
                } else {
                    none()
                }),
        )
        .child(el().absolute(side, HEAD).size(wide, high).child(one(
            "sheet-held",
            [0.0, 0.0],
            [wide, high],
            corner,
        )))
        .children((wide > 0.0).then(|| line(false, side + wide, HEAD + high)))
        .children((high > 0.0).then(|| line(true, side + wide, HEAD + high)));
    let top = el()
        .key("sheet-above")
        .size(more_wide, HEAD + high)
        .child(
            el().absolute(0.0, 0.0)
                .size(more_wide, HEAD)
                .children(letters(above[0], above[2], wide)),
        )
        .child(el().absolute(0.0, HEAD).size(more_wide, high).child(one(
            "sheet-top",
            [wide, 0.0],
            [more_wide, high],
            above,
        )))
        .children((high > 0.0).then(|| line(true, more_wide, HEAD + high)));
    let left = el()
        .key("sheet-beside")
        .sticky_left(0.0)
        .size(side + wide, more_high)
        .fill(look.raised)
        .child(
            el().absolute(0.0, 0.0)
                .size(side, more_high)
                .children(rows(beside[1], beside[3], high)),
        )
        .child(el().absolute(side, 0.0).size(wide, more_high).child(one(
            "sheet-left",
            [0.0, high],
            [wide, more_high],
            beside,
        )))
        .children((wide > 0.0).then(|| line(false, side + wide, more_high)));
    let (pane, sheet) = (main.pane(), drawn.sheet);
    let (pressed, seen) = (key.clone(), key.clone());
    let name = drawn.names.get(sheet).cloned().unwrap_or_default();
    col()
        .key(scroller(main, sheet))
        .label(name)
        .focusable(true)
        .grow(1.0)
        .min_h(0.0)
        .scroll_xy()
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            keys(app, event, tx, &pressed, sheet)
        })
        // The walk that gives handlers their pane does not reach this one.
        .on_scroll_offset_state(move |app: &mut App, at: ScrollPos, tx: &mut Tx| {
            scrolled(app, tx, pane, &seen, sheet, &at);
        })
        .child(
            col()
                .key("sheet-grid")
                .size(side + all_wide, HEAD + all_high)
                .child(
                    row()
                        .key("sheet-head")
                        .sticky_top(0.0)
                        .size(side + all_wide, HEAD + high)
                        .fill(look.raised)
                        .child(corner)
                        .child(top),
                )
                .child(
                    row()
                        .key("sheet-rest")
                        .size(side + all_wide, more_high)
                        .child(left)
                        .child(one(
                            "sheet-cells",
                            [wide, high],
                            [more_wide, more_high],
                            rest,
                        )),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_have_a_head_each_unless_they_are_tiny_or_hidden() {
        assert_eq!(heads(&[0.0, 20.0, 20.0, 40.0], 0.0, 40.0), [0, 2]);
        let tiny: Vec<f32> = (0..=40_000_u16)
            .map(|row| f32::from(row) / 1_000.0)
            .collect();
        assert!(heads(&tiny, 0.0, 40.0).len() <= 11);
        // Narrow rows between others, as forms have them, take no head from the row after them.
        let form = [0.0, 20.0, 23.0, 43.0, 46.0, 66.0, 86.0];
        let heads = heads(&form, 0.0, 86.0);
        assert!(
            [0, 2, 4, 5].iter().all(|row| heads.contains(row)),
            "{heads:?}"
        );
    }
}
