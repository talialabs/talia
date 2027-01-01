//! The list of the changed files beside the diff (`DiffFileTree`): folders that open and close,
//! and files that are brought to the top of the diff when pressed.

use std::rc::Rc;

use rune::{
    Cursor, Drag, El, GrowthSpec, KeyEvent, Phase, ScrollSpec, Tx, col, el, icon, row, text,
};
use talia_native_client::changes::tree::Line;
use talia_native_parts::button::{IconButton, Square};

use crate::app::{App, Main};
use crate::broadcast_view;
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::pane_view;
use crate::tree_keys;

const NARROWEST: f32 = 160.0;
const WIDEST: f32 = 560.0;
/// The web app's key of the width that was dragged, one for a thread's changes and a pull request's.
pub(crate) const TREE_WIDTH: &str = "t3code:diff-file-tree-width";
/// What it takes of the tab before it is dragged.
const USUAL: f32 = 256.0;
/// What is left of the tab for the diff, where there is room for both.
const DIFF_LEAST: f32 = 256.0;
const ROW: f32 = 26.0;
const HEAD: f32 = 36.0;
const INDENT: f32 = 12.0;

/// Whose files the list is of: the Diff tab's, or a pull request's.
pub struct Of {
    /// How each file changed, in the order the lines number them.
    pub changes: fn(&Main) -> Vec<Option<&str>>,
    pub lines: fn(&Main) -> Vec<Line>,
    pub picked: fn(&Main) -> Option<&str>,
    pub some_closed: fn(&Main) -> bool,
    pub toggle_all: fn(&mut Main),
    pub toggle_folder: fn(&mut Main, &str),
    pub pick: fn(&mut Main, usize, &mut Tx),
    pub chosen_width: fn(&Main) -> Option<f32>,
    pub set_width: fn(&mut Main, f32),
}

const CHANGES: Of = Of {
    changes: |main| {
        { main.diff_files().iter() }
            .map(|file| file.entry.change_type.as_deref())
            .collect()
    },
    lines: Main::diff_tree,
    picked: |main| main.diff().picked.as_deref(),
    some_closed: Main::some_folder_closed,
    toggle_all: Main::toggle_all_folders,
    toggle_folder: Main::toggle_folder,
    pick: Main::pick_file,
    chosen_width: |main| main.changes.tree_width,
    set_width: |main, wide| main.changes.tree_width = Some(wide),
};

/// In a narrower tab there is no room for the two beside each other: the files stand over the diff.
fn stands_over(wide: f32) -> bool {
    wide < NARROWEST + DIFF_LEAST
}

/// How high the files over the diff are at the most, and never more than half of the tab.
const OVER: f32 = 200.0;

/// What a list of files remembers for when it goes from beside the diff to over it, or back: it
/// draws only the rows in view, and the one with the keyboard may be out of it then.
#[derive(Default)]
pub struct Rested {
    over: Option<bool>,
    /// The row that had the keyboard last, and whether with its ring.
    row: Option<(String, bool)>,
}

/// The list `key` was laid out, over the diff or beside it. Says whether it goes to a row.
fn laid_out(main: &mut Main, tx: &mut Tx, of: &'static Of, key: &str, over: bool) -> bool {
    let rested = main.changes.tree_rested.entry(key.to_owned()).or_default();
    let before = rested.over.replace(over);
    if before.is_none_or(|before| before == over) {
        return false;
    }
    let free = tx.focused().is_none() || tx.focus_within(key);
    if let Some((row, ring)) = rested.row.clone().filter(|_| free) {
        tx.scroll_into_view_in(key, row.as_str());
        tx.focus_when_shown_in(key, row, ring);
        return true;
    }
    let Some(picked) = (of.picked)(main) else {
        return false;
    };
    tx.scroll_into_view_in(key, picked);
    true
}

/// The diff and, where they are shown, its files: at its right, or over it in a narrow tab, `wide`
/// points across.
pub fn beside(key: &'static str, diff: El, files: Option<[El; 2]>, wide: f32) -> El {
    if stands_over(wide) {
        let files = files.map(|[_, column]| column);
        let body = col().key(key).grow(1.0).min_h(0.0);
        return body.children(files).child(diff);
    }
    let body = row().key(key).grow(1.0).min_h(0.0);
    body.child(diff).children(files.into_iter().flatten())
}

fn wide_of(main: &Main, of: &Of, wide: f32) -> f32 {
    let usual = (wide * 0.4).clamp(NARROWEST, USUAL);
    let most = (wide - DIFF_LEAST).clamp(usual, WIDEST);
    (of.chosen_width)(main)
        .unwrap_or(usual)
        .clamp(NARROWEST, most)
}

/// The bar at its left edge, which is dragged to size it.
fn handle(look: &Look, of: &'static Of, at: f32) -> El {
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
                (of.set_width)(main, width);
                if drag.phase == Phase::Up {
                    main.keep_preference(TREE_WIDTH, f64::from(width).into());
                }
            }
        })
}

fn head(look: &Look, main: &Main, of: &'static Of, count: usize, lines: &[Line]) -> El {
    let folders = lines.iter().any(|line| line.file.is_none());
    let all = folders.then(|| {
        let closed = (of.some_closed)(main);
        let (words, sign) = if closed {
            ("Expand all folders", &icons::CHEVRONS_OUT)
        } else {
            ("Collapse all folders", &icons::CHEVRONS_IN)
        };
        IconButton::new(sign, words)
            .size(Square::Xs)
            .icon_size(14.0)
            .build(look.paint())
            .key("diff-tree-all")
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    (of.toggle_all)(main);
                }
            })
    });
    row()
        .h(HEAD)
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

/// The list of the tree in the pane `pane`.
fn list_key(pane: &str) -> String {
    format!("diff-tree-list:{pane}")
}

/// The arrows of the row on line `at`.
fn arrows(
    of: &'static Of,
    lines: Rc<Vec<Line>>,
    at: usize,
    list: String,
) -> impl Fn(&mut App, &KeyEvent, &mut Tx) -> bool + 'static {
    move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
        let shape = |line: &Line| tree_keys::Shape {
            depth: line.depth,
            folder: line.file.is_none(),
            open: line.open,
        };
        match tree_keys::arrow(&lines, at, event, shape) {
            Some(tree_keys::Arrow::Go(to)) => {
                tree_keys::go(tx, &list, &to.path);
                true
            }
            Some(tree_keys::Arrow::Turn(folder)) => {
                let main = app.main_mut();
                main.map(|main| (of.toggle_folder)(main, &folder.path))
                    .is_some()
            }
            None => false,
        }
    }
}

fn line(
    look: &Look,
    main: &Main,
    of: &'static Of,
    changes: &[Option<String>],
    lines: &Rc<Vec<Line>>,
    at: usize,
) -> El {
    let Some(line) = lines.get(at) else {
        return el();
    };
    let list = list_key(&main.pane_key());
    let (rests, row_key) = (list.clone(), line.path.clone());
    let file = line.file.and_then(|index| changes.get(index));
    let shown = row()
        .key("line")
        .role("treeitem")
        .focusable(true)
        .on_key(arrows(of, Rc::clone(lines), at, list))
        .on_focus_change(move |app: &mut App, on: bool, tx: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            let rested = main.changes.tree_rested.entry(rests.clone()).or_default();
            if on {
                rested.row = Some((row_key.clone(), tx.focus_visible()));
            } else if tx.focused().is_some() {
                // It went elsewhere; a row that is only no longer drawn gets it back.
                rested.row = None;
            }
        })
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
                    (of.toggle_folder)(main, &path);
                }
            })
            .child(icon(chevron, 12.0).color(look.muted))
            .child(icon(&icons::FOLDER, 14.0).color(look.muted))
            .child(name);
    };
    let picked = (of.picked)(main) == Some(&line.path);
    let (mark, ink) = letter(look, file.as_deref());
    let shown = shown
        .a11y_selected(picked)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                (of.pick)(main, index, tx);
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
    list(app, main, &CHANGES, dark, wide)
}

/// The same of any set of files.
pub fn list(app: &App, main: &Main, of: &'static Of, dark: bool, wide: f32) -> [El; 2] {
    let look = app.look(dark);
    let lines = Rc::new((of.lines)(main));
    let changes: Rc<Vec<Option<String>>> = Rc::new(
        { (of.changes)(main).into_iter() }
            .map(|change| change.map(str::to_owned))
            .collect(),
    );
    let head = head(look, main, of, changes.len(), &lines);
    let count = lines.len();
    let keys = Rc::clone(&lines);
    let wanted = wide_of(main, of, wide);
    let pane = main.pane();
    let list = col()
        .role("tree")
        .label("Changed files")
        .focus_group()
        .w_full()
        .py(4.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            ROW,
            move |_: &App, index| {
                let path = keys.get(index).map(|line| line.path.clone());
                path.unwrap_or_default().into()
            },
            broadcast_view::rows(move |app: &App, index| {
                pane_view::later(app, pane, |main| {
                    line(app.look(dark), main, of, &changes, &lines, index)
                })
            }),
        );
    let column = col().key("diff-tree").min_h(0.0);
    let over = stands_over(wide);
    let place = list_key(&main.pane_key());
    let column = if over {
        #[expect(clippy::cast_precision_loss, reason = "a count of files")]
        let all = HEAD + 8.0 + count as f32 * ROW;
        column
            .h(all.min(OVER))
            .max_h_frac(0.5)
            .shrink()
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
    } else {
        column.w(wanted)
    };
    let column = column.child(head).child(
        col()
            .key(place.clone())
            .on_layout_tx(move |app: &mut App, _: [f32; 4], tx: &mut Tx| {
                let goes =
                    { app.main_mut() }.is_some_and(|main| laid_out(main, tx, of, &place, over));
                if !goes {
                    tx.live_only();
                }
            })
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(list),
    );
    [handle(look, of, wanted), column]
}
