//! The list of the changed files beside the diff (`DiffFileTree`): folders that open and close,
//! and files that are brought to the top of the diff when pressed.

use std::rc::Rc;

use rune::{Cursor, Drag, El, GrowthSpec, Phase, ScrollSpec, Tx, col, el, icon, row, text};
use talia_native_client::changes::tree::Line;

use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};

const NARROWEST: f32 = 160.0;
const WIDEST: f32 = 560.0;
/// The web app's key of the width that was dragged.
pub(crate) const TREE_WIDTH: &str = "t3code:diff-file-tree-width";
/// What it takes of the tab before it is dragged.
const USUAL: f32 = 256.0;
/// What is left of the tab for the diff, where there is room for both.
const DIFF_LEAST: f32 = 256.0;
const ROW: f32 = 26.0;
const INDENT: f32 = 12.0;

/// Its width, in a tab `wide` points across.
#[must_use]
pub fn width(main: &Main, wide: f32) -> f32 {
    let usual = (wide * 0.4).clamp(NARROWEST, USUAL);
    let most = (wide - DIFF_LEAST).clamp(usual, WIDEST);
    main.changes
        .tree_width
        .unwrap_or(usual)
        .clamp(NARROWEST, most)
}

/// The bar at its left edge, which is dragged to size it.
fn handle(look: &Look, at: f32) -> El {
    el().key("diff-tree-resize")
        .role("separator")
        .label("Resize Changes files")
        .w(5.0)
        .h_full()
        .border_sides([0.0, 0.0, 0.0, 1.0], look.line)
        .cursor(Cursor::ResizeColumn)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            if drag.phase == Phase::Down {
                drag.data = at;
                return;
            }
            if let Some(main) = app.main_mut() {
                let width = (drag.data - drag.dx).clamp(NARROWEST, WIDEST);
                main.changes.tree_width = Some(width);
                if drag.phase == Phase::Up {
                    main.keep_preference(TREE_WIDTH, f64::from(width).into());
                }
            }
        })
}

fn head(look: &Look, main: &Main, lines: &[Line]) -> El {
    let count = main.diff_files().len();
    let folders = lines.iter().any(|line| line.file.is_none());
    let all = folders.then(|| {
        let closed = main.some_folder_closed();
        let (words, sign) = if closed {
            ("Expand all folders", &icons::CHEVRONS_OUT)
        } else {
            ("Collapse all folders", &icons::CHEVRONS_IN)
        };
        el().key("diff-tree-all")
            .role("button")
            .focusable(true)
            .label(words)
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .hover_fill(look.hover)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_all_folders();
                }
            })
            .child(icon(sign, 14.0).color(look.muted))
    });
    row()
        .h(36.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(text("Files").font(TINY_MEDIUM).color(look.text).grow(1.0))
        .child(text(count.to_string()).font(TINY).color(look.muted))
        .children(all)
}

/// The letter a file's change is shown with.
fn letter(look: &Look, change: Option<&str>) -> (&'static str, rune::Color) {
    match change {
        Some("new") => ("A", look.added),
        Some("deleted") => ("D", look.removed),
        Some("rename-pure" | "rename-changed") => ("R", look.working),
        _ => ("M", look.working),
    }
}

fn line(look: &Look, main: &Main, line: &Line) -> El {
    let file = line.file.and_then(|index| main.diff_files().get(index));
    let shown = row()
        .key("line")
        .role("treeitem")
        .focusable(true)
        .label(line.path.trim_end_matches('/').to_owned())
        .w_full()
        .h(ROW)
        .pl(8.0 + INDENT * line.depth as f32)
        .pr(10.0)
        .gap(6.0)
        .items_center()
        .hover_fill(look.hover);
    let name = text(line.name.clone())
        .font(SMALL)
        .color(look.text)
        .truncate()
        .min_w(0.0)
        .grow(1.0);
    let Some((index, file)) = line.file.zip(file) else {
        let path = line.path.clone();
        let chevron = if line.open {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON
        };
        return shown
            .expanded(line.open)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_folder(&path);
                }
            })
            .child(icon(chevron, 12.0).color(look.muted))
            .child(icon(&icons::FOLDER, 14.0).color(look.muted))
            .child(name);
    };
    let picked = main.changes.picked.as_deref() == Some(&line.path);
    let (mark, ink) = letter(look, file.entry.change_type.as_deref());
    let shown = shown
        .a11y_selected(picked)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.pick_file(index, tx);
            }
        })
        // Where a folder has its chevron.
        .child(el().w(12.0))
        .child(icon(&icons::FILE, 14.0).color(look.muted))
        .child(name)
        .child(text(mark).font(TINY_MEDIUM).color(ink));
    if picked {
        shown.fill(look.hover)
    } else {
        shown
    }
}

/// The column at the right of the diff, in a tab `wide` points across.
pub fn view(app: &App, main: &Main, dark: bool, wide: f32) -> [El; 2] {
    let look = app.look(dark);
    let lines = Rc::new(main.diff_tree());
    let head = head(look, main, &lines);
    let keys = Rc::clone(&lines);
    let wanted = width(main, wide);
    let list = col()
        .role("tree")
        .label("Changed files")
        .w_full()
        .py(4.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            lines.len(),
            ROW,
            move |_: &App, index| {
                let path = keys.get(index).map(|line| line.path.clone());
                path.unwrap_or_default().into()
            },
            move |app: &App, index| {
                let (Some(main), Some(one)) = (app.main(), lines.get(index)) else {
                    return el();
                };
                line(app.look(dark), main, one)
            },
        );
    let column = col()
        .key("diff-tree")
        .w(wanted)
        .min_h(0.0)
        .child(head)
        .child(
            col()
                .key("diff-tree-list")
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        );
    [handle(look, wanted), column]
}
