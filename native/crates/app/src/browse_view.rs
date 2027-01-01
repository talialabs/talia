//! Browsing a project: its tree, going to a file, searching in all files: what is drawn. After the
//! web app's `FileBrowserPanel.tsx`, `ProjectFilePicker.tsx` and `ProjectContentSearchDialog.tsx`.

mod file;
mod head;

pub(crate) use file::{find_bar, forget_painted, listing, marks, open as find_in_file};
pub(crate) use head::{menu as head_menu, steps};

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use rune::{
    Color, Cursor, Drag, El, GrowthSpec, Icon, Key, KeyEvent, Phase, PointerEvent, PointerPress,
    ScrollSpec, Span, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::{Menu, MenuEntry, MenuItem, TextInput};
use talia_native_client::browse::{self as calls, Entry, Line, Switches};
use talia_native_client::file_tools::{self, Form};
use talia_native_parts::button::{Button, IconButton, Square, Variant};
use talia_native_parts::command::{self, Command, Row, hint};
use talia_native_parts::wait::after_a_moment;

use crate::app::browse::{Instead, Mark, Tree, WAKE};
use crate::app::drag::DISTANCE;
use crate::app::right::Surface;
use crate::app::{App, Main, PaneId, Screen};
use crate::broadcast_view;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::palette_view::keycap;
use crate::tree_keys;
use crate::{composer, file_icons, file_view, icons, pane_view, tabs_view};

/// The filter field of the tree.
pub const FILTER: &str = "files-filter";
const PICKER_FIELD: &str = "file-picker-input";
const SEARCH_FIELD: &str = "content-search-input";
/// The keys of what scrolls under them.
const PICKER_ROWS: &str = "picker-list";
const HITS: &str = "results";

const ROW: f32 = 26.0;
const INDENT: f32 = 12.0;
/// How narrow and how wide the tree beside a file can be made, and what the file keeps.
const TREE: (f32, f32) = (160.0, 560.0);
const FILE: f32 = 256.0;
/// How much a pane ends short of its column.
const SHORT: f32 = 8.0;
/// The width of a column from which the tree stands beside the open file: where both have their
/// least. Below it the tree opens in the place of the file. On purpose not as the web app, which
/// has them side by side in every side pane and leaves the file a strip (`FileExplorerPane.tsx`).
const SIDE: f32 = TREE.0 + FILE + SHORT;
/// How wide the path after a file's name may be: 45% of a row.
const PICKER_PATH: f32 = 252.0;
/// The column of the numbers of the lines that were found, which grows with a number that has no room in
/// it, by how wide a digit is at most in a font of its size; and the file over them.
const HIT_NUMBER: f32 = 40.0;
const DIGIT: f32 = 0.61;
const HIT_FILE: f32 = 30.0;
const HIT_SIDE: f32 = 8.0;

/// The web app's key of whether the file explorer is beside an open file.
pub(crate) const EXPLORER_OPEN: &str = "t3code.fileExplorerOpen";
/// And that of how wide it is.
pub(crate) const EXPLORER_WIDTH: &str = "t3code.fileExplorerWidth";

fn filter_edit<'a>(app: &'a mut App, folder: &str) -> &'a mut TextEdit {
    let filter = match &mut app.screen {
        Screen::Main(main) => main.tree_filter_of(folder),
        Screen::Pairing(_) => None,
    };
    filter.unwrap_or(&mut app.nowhere)
}

fn filtered(app: &mut App, tx: &mut Tx) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| main.tree_filtered(now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

/// Empties the filter field. False where it was empty.
fn clear_filter(app: &mut App, tx: &mut Tx) -> bool {
    let Some(tree) = app.main_mut().and_then(Main::tree_mut) else {
        return false;
    };
    let has = !tree.filter.text.is_empty();
    if has {
        tree.filter.replace_text("");
        filtered(app, tx);
    }
    has
}

/// Return opens the first match; Escape clears the field.
fn filter_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
        return false;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    match event.key {
        Key::Enter => {
            if let Some(path) = main.first_match()
                && !tx.key_repeat()
            {
                main.open_project_file(&path, None, false);
            }
            true
        }
        Key::Escape => clear_filter(app, tx),
        _ => false,
    }
}

fn button(look: &Look, key: &'static str, label: &'static str, sign: &'static Icon) -> El {
    IconButton::new(sign, label)
        .size(Square::Xs)
        .icon_size(14.0)
        .build(look.paint())
        .key(key)
}

/// The field, "Expand all folders" and "Refresh files".
fn subheader(look: &Look, main: &Main, tree: &Tree, project: &str) -> El {
    let folder = main.project_folder().unwrap_or_default();
    let field = TextInput::new(&tree.filter)
        .label(format!("Search {project} files"))
        .placeholder("Search files")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_change(filtered)
        .on_edit(move |app: &mut App| filter_edit(app, &folder))
        .build(&look.kit)
        .key(FILTER)
        .radius(7.0)
        .on_key_preview(filter_key);
    let all = tree.all_expanded().map(|all| {
        let (words, sign) = if all {
            ("Collapse all folders", &icons::CHEVRONS_IN)
        } else {
            ("Expand all folders", &icons::CHEVRONS_OUT)
        };
        button(look, "files-all", words, sign).on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_whole_tree();
            }
        })
    });
    row()
        .key("files-head")
        .px(8.0)
        .py(6.0)
        .gap(4.0)
        .items_center()
        .child(col().key("files-field").grow(1.0).min_w(0.0).child(field))
        .children(all)
        .child(
            // What it would ask for is on its way already.
            if tree.loading() {
                button(look, "files-refresh", "Refreshing…", &icons::SYNC)
                    .aria_disabled(true)
                    .opacity(0.5)
            } else {
                button(look, "files-refresh", "Refresh files", &icons::SYNC).on_press(
                    |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.refresh_files();
                        }
                    },
                )
            },
        )
}

/// One centred state in place of the tree.
fn state(look: &Look, sign: &'static Icon, title: &str, words: String) -> El {
    col()
        .key("files-state")
        .role("status")
        .grow(1.0)
        .center()
        .gap(6.0)
        .px(16.0)
        .child(icon(sign, 20.0).color(look.muted))
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(text(words).font(TINY).color(look.muted).wrap())
}

fn note(look: &Look, key: &'static str, words: impl Into<String>) -> El {
    col()
        .key(key)
        .role("status")
        .px(12.0)
        .py(4.0)
        .child(text(words.into()).font(TINY).color(look.muted).wrap())
}

fn files_loading(look: &Look) -> El {
    let key = "files-loading";
    after_a_moment(key, note(look, key, "Loading files…"))
}

/// The letter and colour of Git's mark.
fn mark_of(look: &Look, mark: Mark) -> (&'static str, Color, &'static str) {
    match mark {
        Mark::Added => ("A", look.done, "added"),
        Mark::Modified => ("M", look.working, "modified"),
        Mark::Deleted => ("D", look.failed, "deleted"),
        Mark::Renamed => ("R", look.working, "renamed"),
        Mark::Untracked => ("U", look.done, "untracked"),
        Mark::Inside => ("•", look.working, "has changes"),
    }
}

/// What a row of the tree that is dragged carries: its path, and the folder it is in.
#[derive(Clone)]
pub(crate) struct TreeDrag {
    cwd: String,
    path: String,
    folder: bool,
}

impl Main {
    /// A row of a tree was let go on a message field: the thread's, or that of the side chat
    /// `side`. A tree of another folder writes the path in full.
    pub(crate) fn drop_path(&mut self, dragged: &TreeDrag, side: Option<&str>) {
        let here = self.project_folder().as_ref() == Some(&dragged.cwd);
        let path = match here {
            true => dragged.path.clone(),
            false => file_tools::absolute(&dragged.cwd, &dragged.path),
        };
        match side {
            Some(thread) => self.add_to_side_message(thread, &path),
            None => self.add_to_message(&path),
        }
    }
}

struct Rows {
    /// The pane the tree is in, and the folder it lists.
    pane: PaneId,
    cwd: Option<String>,
    lines: Rc<[Line]>,
    marks: HashMap<String, Mark>,
    /// The file that is open.
    shown: Option<String>,
}

/// The arrows of the row on line `at`.
fn arrows(
    lines: Rc<[Line]>,
    at: usize,
    list: String,
) -> impl Fn(&mut App, &KeyEvent, &mut Tx) -> bool + 'static {
    move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
        let shape = |line: &Line| tree_keys::Shape {
            depth: line.depth,
            folder: line.folder,
            open: line.folder && line.open,
        };
        match tree_keys::arrow(&lines, at, event, shape) {
            Some(tree_keys::Arrow::Go(to)) => {
                tree_keys::go(tx, &list, &to.path);
                true
            }
            Some(tree_keys::Arrow::Turn(folder)) => {
                let main = app.main_mut();
                main.map(|main| main.toggle_folder_of_tree(&folder.path))
                    .is_some()
            }
            None => false,
        }
    }
}

/// The list of the tree in the pane `pane`.
fn list_key(pane: &str) -> String {
    format!("files-list:{pane}")
}

fn line(look: &Look, tree: &Tree, rows: &Rows, at: usize, list: String) -> El {
    let Some(one) = rows.lines.get(at) else {
        return el();
    };
    let mark = rows.marks.get(&one.path).map(|&mark| mark_of(look, mark));
    let ink = if one.ignored { look.faint } else { look.text };
    let mut label = one.name.clone();
    if let Some((_, _, said)) = mark {
        label = format!("{label}, {said}");
    }
    if one.ignored {
        label = format!("{label}, ignored");
    }
    let (path, folder) = (one.path.clone(), one.folder);
    let dragged = rows.cwd.clone().map(|cwd| TreeDrag {
        cwd,
        path: one.path.clone(),
        folder: one.folder,
    });
    let shown = row()
        .role("treeitem")
        .focusable(true)
        .label(label)
        .w_full()
        .h(ROW)
        .pl(8.0 + INDENT * one.depth as f32)
        .pr(10.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .on_key(arrows(Rc::clone(&rows.lines), at, list))
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_entry_menu(&path, folder, at);
            }
        });
    let shown = match dragged {
        Some(dragged) => draggable(shown, dragged, rows.pane, look.kit.dark),
        None => shown,
    };
    let name = text(one.name.clone())
        .font(SMALL)
        .color(ink)
        .truncate()
        .min_w(0.0)
        .grow(1.0);
    let mark = mark.map(|(letter, color, _)| text(letter).font(TINY_MEDIUM).color(color));
    let path = one.path.clone();
    if one.folder {
        let chevron = if one.open {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON
        };
        let loading = one.open && tree.loading_folder(&one.path);
        return shown
            .expanded(one.open)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_folder_of_tree(&path);
                }
            })
            .child(icon(chevron, 12.0).color(look.muted))
            .child(icon(&icons::FOLDER, 14.0).color(look.muted))
            .child(name)
            .children(loading.then(|| text("Loading…").font(TINY).color(look.muted)))
            .children(mark);
    }
    let open = rows.shown.as_deref() == Some(&one.path);
    let kept = path.clone();
    let shown = shown
        .a11y_selected(open)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_project_file(&path, None, true);
            }
        })
        .on_double_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_project_file(&kept, None, false);
            }
        })
        // Where a folder has its chevron.
        .child(el().w(12.0))
        .child(file_sign(look, &one.path))
        .child(name)
        .children(mark);
    if open { shown.fill(look.hover) } else { shown }
}

/// A row that can be let go over a message field. A press that stays where it is opens it.
fn draggable(line: El, dragged: TreeDrag, pane: PaneId, dark: bool) -> El {
    let (path, folder) = (dragged.path.clone(), dragged.folder);
    line.drag_payload(dragged)
        .drag_preview(move |app: &App| carried(app.look(dark), &path, folder))
        .drag_preview_opacity(CARRIED_OPACITY)
        .drag_threshold(DISTANCE)
        .click_slop(DISTANCE)
        .on_payload_drag_start(move |app: &mut App, _, _: &mut Tx| {
            pane_view::act_in(app, pane, |app| app.dragging.path = true);
        })
        .on_payload_drag_end(|app: &mut App, _, _: &mut Tx| app.dragging.path = false)
}

/// What T3 Code's drag image is drawn with (`FileTreeView`).
const CARRIED_OPACITY: f32 = 0.85;
/// A longer name is cut off.
const CARRIED_WIDEST: f32 = 280.0;

/// The row on the pointer: on a ground of its own, so that no words under it show through.
fn carried(look: &Look, path: &str, folder: bool) -> El {
    let sign = if folder {
        icon(&icons::FOLDER, 14.0).color(look.muted)
    } else {
        file_sign(look, path)
    };
    let name = path.rsplit('/').next().unwrap_or(path);
    row()
        .max_w(CARRIED_WIDEST)
        .h(ROW)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(sign)
        .child(
            text(name.to_owned())
                .font(SMALL)
                .color(look.text)
                .truncate()
                .min_w(0.0),
        )
}

/// The tree with its field, for a tab `"Files"` and beside or in place of an open file.
fn tree(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let project = main.thread_project_name();
    let Some(tree) = main.tree() else {
        let words = files_loading(look);
        return col().key("files").grow(1.0).min_h(0.0).child(words);
    };
    let lines = tree.lines();
    let instead = tree.instead(&lines);
    let head = subheader(look, main, tree, &project);
    let error = tree.error().filter(|_| instead.is_none()).map(|why| {
        el().key("files-error")
            .role("button")
            .focusable(true)
            .label("Retry")
            .px(12.0)
            .py(6.0)
            .hover_fill(look.hover)
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.refresh_files();
                }
            })
            .child(
                text(format!("{why} Click to retry."))
                    .font(TINY)
                    .color(look.failed)
                    .wrap(),
            )
    });
    let more = tree.truncated().then(|| {
        note(
            look,
            "files-more",
            "More matches available. Refine your search.",
        )
    });
    let loading =
        (tree.loading() && lines.is_empty() && instead.is_none()).then(|| files_loading(look));
    let body = match instead {
        Some(Instead::Failed(why)) => state(look, &icons::WARNING, "Can't list files", why).child(
            Button::new("Retry")
                .variant(Variant::Outline)
                .build(look.paint())
                .key("files-retry")
                .on_press(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.refresh_files();
                    }
                }),
        ),
        Some(Instead::Empty) => state(
            look,
            &icons::FOLDER,
            "No files yet",
            format!("{project} is empty. Files the agent creates show up here."),
        ),
        Some(Instead::NoMatch(query)) => state(
            look,
            &icons::SEARCH,
            "No matching files",
            format!("Nothing in {project} matches \"{query}\"."),
        ),
        None => list(main, dark, lines, &project),
    };
    col()
        .key("files")
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .children(error)
        .children(more)
        .children(loading)
        .child(body)
}

fn list(main: &Main, dark: bool, lines: Rc<[Line]>, project: &str) -> El {
    let shown = match main.surface() {
        Some(Surface::File(path)) => Some(path.clone()),
        _ => None,
    };
    let rows = Rc::new(Rows {
        pane: main.pane(),
        cwd: main.project_folder(),
        lines,
        marks: main.marks(),
        shown,
    });
    let keys = Rc::clone(&rows);
    let count = rows.lines.len();
    let pane = main.pane();
    let virtual_rows = col()
        .key("files-rows")
        .role("tree")
        .label(format!("{project} files"))
        // Arrows, Home and End go from row to row, and Tab stops in the tree once.
        .focus_group()
        .w_full()
        .px(6.0)
        .pb(8.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            ROW,
            move |_: &App, index| {
                let line = keys.lines.get(index);
                line.map(|line| line.path.clone())
                    .unwrap_or_default()
                    .into()
            },
            broadcast_view::rows(move |app: &App, index| {
                pane_view::later(app, pane, |main| {
                    let list = list_key(&main.pane_key());
                    match main.tree() {
                        Some(tree) => line(app.look(dark), tree, &rows, index, list),
                        None => el(),
                    }
                })
            }),
        );
    col()
        .key(list_key(&main.pane_key()))
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(virtual_rows)
}

/// The "Files" tab.
pub fn panel(app: &App, main: &Main, dark: bool) -> El {
    col().grow(1.0).min_h(0.0).child(tree(app, main, dark))
}

/// The buttons of an open file's header. `stacked`: the pane has no room for the tree beside the
/// file.
pub fn file_buttons(app: &App, main: &Main, path: &str, dark: bool, stacked: bool) -> Vec<El> {
    let look = app.look(dark);
    let mut buttons = Vec::new();
    let browsing = stacked && main.browsing.as_deref() == Some(path);
    let mention = path.to_owned();
    buttons.push(
        button(look, "file-add", "Add to chat", &icons::MESSAGE_PLUS).on_press(
            move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.add_to_message(&mention);
                    composer::focus(main, tx);
                }
            },
        ),
    );
    buttons.push(head::open_in(look, main, path));
    if !browsing {
        buttons.extend(file::buttons(app, main, path, dark));
    }
    // The same button in the same place at every width, so that neither the pointer nor the
    // keyboard loses it when the pane is made narrower.
    let shown = if stacked {
        browsing
    } else {
        !main.browse.explorer_hidden
    };
    let words = if shown {
        "Hide file explorer"
    } else {
        "Show file explorer"
    };
    let path = path.to_owned();
    let toggle = button(look, "file-explorer", words, &icons::FOLDER_TREE)
        .checked(shown)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                if stacked {
                    main.browse_in_place((!shown).then(|| path.clone()));
                } else {
                    main.browsing = None;
                    main.browse.explorer_hidden = shown;
                    main.keep_preference(EXPLORER_OPEN, (!shown).into());
                }
                main.load_tree_now();
            }
        });
    buttons.push(if shown {
        toggle.fill(look.hover)
    } else {
        toggle
    });
    buttons
}

/// An open file's tab: the file, with the tree beside it where there is room, or in its place
/// when asked.
pub fn file_tab(app: &App, main: &Main, dark: bool, path: &str, wide: f32) -> El {
    let look = app.look(dark);
    let stacked = wide < SIDE;
    main.one_at_a_time.set(stacked);
    let head = file_view::head(look, app, main, path, dark, stacked);
    let browsing = stacked && main.browsing.as_deref() == Some(path);
    let file = file_view::view(look, app, main, path, dark);
    let file = col()
        .key(format!("file-turn:{}", main.file_turn(path, browsing)))
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(file);
    let file = col()
        .key("file-preview")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .child(file)
        // Also a pane that was made narrower or wider brings the tree into its place, or takes it away.
        .on_layout_tx(|app: &mut App, _: [f32; 4], tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.hush_behind_tree();
            }
            tx.live_only();
        });
    let explorer = (!stacked && !main.browse.explorer_hidden).then(|| {
        let most = (wide - SHORT - FILE).clamp(TREE.0, TREE.1);
        let width = main.explorer_width().clamp(TREE.0, most);
        col()
            .key("file-explorer-pane")
            .role("complementary")
            .label("File explorer")
            .w(width)
            .min_h(0.0)
            .border_sides([0.0, 0.0, 0.0, 1.0], look.line)
            .child(tree(app, main, dark))
            .child(explorer_edge(look, width, most))
    });
    // In a row also without the tree, so what it holds is not moved when the tree comes or goes. In
    // the place of the file the tree only hides it: it is at the same lines afterwards.
    let body = row()
        .key("file-body")
        .hidden(browsing)
        .grow(1.0)
        .min_h(0.0)
        .child(file)
        .children(explorer);
    let instead = browsing.then(|| tree(app, main, dark));
    col()
        .grow(1.0)
        .min_h(0.0)
        .child(head)
        .child(body)
        .children(instead)
}

/// The tree's left edge, which is dragged, and moved by the arrow keys while it has the keyboard.
fn explorer_edge(look: &Look, width: f32, most: f32) -> El {
    el().key("file-explorer-edge")
        .role("separator")
        .label("Resize file explorer")
        .focusable(true)
        .absolute(-3.0, 0.0)
        .w(6.0)
        .h_full()
        .paint_order(1)
        .cursor(Cursor::ResizeColumn)
        .hover_fill(look.hover)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            let to = |drag: &Drag| (drag.data - drag.dx).clamp(TREE.0, most);
            match drag.phase {
                Phase::Down => drag.data = width,
                Phase::Move => main.size_explorer(to(drag), false),
                // A press without a drag changes nothing.
                Phase::Up if drag.dx != 0.0 => main.size_explorer(to(drag), true),
                Phase::Up => {}
            }
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let mods = event.mods;
            let to = match event.key {
                _ if mods.cmd || mods.ctrl || mods.alt => return false,
                Key::Left => width + 16.0,
                Key::Right => width - 16.0,
                Key::Home => TREE.0,
                Key::End => most,
                _ => return false,
            };
            if let Some(main) = app.main_mut() {
                main.size_explorer(to.clamp(TREE.0, most), true);
            }
            true
        })
}

/// What an entry of a menu does.
type Act = Rc<dyn Fn(&mut Main, &mut Tx)>;

/// The menu of a row of the tree, at the point that was right-clicked.
pub fn menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(entry) = main.entry_menu() else {
        return;
    };
    let path = entry.path.clone();
    let folder = entry.folder;
    let mut menu = Menu::new("files-menu")
        .label(format!("Actions for {}", calls::name(&path)))
        .at(entry.at.x, entry.at.y)
        .open(true)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_entry_menu();
            }
        });
    let item = |words: &str, act: Act| {
        MenuItem::new(words).on_select_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_entry_menu();
                act(main, tx);
            }
        })
    };
    let on = |act: fn(&mut Main, &str, &mut Tx)| -> Act {
        let path = path.clone();
        Rc::new(move |main: &mut Main, tx: &mut Tx| act(main, &path, tx))
    };
    if !folder {
        menu = menu.item(item(
            "Open in new tab",
            on(|main, path, _| {
                main.open_project_file(path, None, false);
            }),
        ));
        if file_tools::form(&path) == Form::Markdown {
            menu = menu.item(item(
                "Open preview",
                on(|main, path, _| {
                    main.set_rendered(path, true);
                    main.open_project_file(path, None, false);
                }),
            ));
        }
    }
    let editors = main.editors();
    if editors.iter().any(|(id, _)| *id == "file-manager") {
        menu = menu.item(item(
            "Open",
            on(|main, path, _| {
                main.open_outside(path, "file-manager", false, "Could not open file".into());
            }),
        ));
    }
    let config = main.server_config().value();
    if config["shellRevealInFileManager"] == true
        && editors.iter().any(|(id, _)| *id == "file-manager")
    {
        let words = if cfg!(target_os = "macos") {
            "Reveal in Finder"
        } else if cfg!(target_os = "windows") {
            "Reveal in File Explorer"
        } else {
            "Reveal in Files"
        };
        menu = menu.item(item(
            words,
            on(|main, path, _| {
                main.open_outside(path, "file-manager", true, "Unable to reveal file".into());
            }),
        ));
    }
    let others: Vec<(&'static str, &'static str)> = editors
        .into_iter()
        .filter(|(id, _)| *id != "file-manager")
        .collect();
    if !others.is_empty() {
        let choices = others
            .into_iter()
            .map(|(editor, name)| {
                let path = path.clone();
                let act = Rc::new(move |main: &mut Main, _: &mut Tx| {
                    main.open_outside(&path, editor, false, format!("Could not open in {name}"));
                });
                MenuEntry::Item(Box::new(item(name, act)))
            })
            .collect();
        menu = menu.item(
            MenuItem::new("Open with")
                .submenu(choices, entry.submenu)
                .on_submenu(|app: &mut App, open| {
                    if let Some(main) = app.main_mut() {
                        main.entry_submenu(open);
                    }
                }),
        );
    }
    if let Some(downloads) = app.downloads.clone().filter(|_| !folder) {
        let path = path.clone();
        let act = Rc::new(move |main: &mut Main, _: &mut Tx| {
            main.download_file(downloads.clone(), &path);
        });
        menu = menu.item(item("Download", act));
    }
    menu = menu.item(item(
        "Copy path",
        on(|main, path, tx| {
            if let Some(whole) = main.absolute(path) {
                tx.copy(whole);
            }
        }),
    ));
    menu = menu.item(item(
        "Copy mention",
        on(|_, path, tx| tx.copy(Main::mention(path))),
    ));
    menu = menu.item(item(
        "Add to chat",
        on(|main, path, tx| {
            main.add_to_message(path);
            composer::focus(main, tx);
        }),
    ));
    menu.build_overlay(&app.look(dark).kit, layer);
}

// The two dialogs.

/// The icon of the file's kind.
fn file_sign(look: &Look, path: &str) -> El {
    file_icons::of_path(path, look.kit.dark)
        .unwrap_or_else(|| icon(&icons::FILE, 14.0).color(look.muted))
}

/// The keys of "Go to file" and of the search in files. `open` is off while the rows shown answer
/// what was typed before.
fn foot(look: &Look, open: bool, last: Option<String>) -> El {
    let paint = look.paint();
    let hints = [
        Some(hint(paint, &["↑", "↓"], "Navigate")),
        open.then(|| hint(paint, &["Enter"], "Open file")),
        Some(hint(paint, &["Esc"], "Back")),
    ];
    command::foot(paint, hints.into_iter().flatten(), last)
}

/// Spans that make the matched parts of `value` heavier and darker.
fn marked(look: &Look, value: &str, ranges: &[Range<usize>]) -> El {
    let mut spans = Vec::new();
    for range in ranges {
        spans.push(
            Span::new(range.start, range.end)
                .color(look.title)
                .weight(600.0),
        );
    }
    text(value.to_owned()).spans(spans)
}

fn picker_row_key(index: usize) -> String {
    format!("picker-{index}")
}

fn picker_edit(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.picker_input() {
            Some(input) => input,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn close_picker(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.close_picker();
        composer::focus(main, tx);
    }
}

fn picker_typed(app: &mut App, tx: &mut Tx) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| main.picker_changed(now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
    tx.scroll_into_view_in(PICKER_ROWS, picker_row_key(0));
}

/// The caret goes with a file opened from one of the dialogs: they give it back to the message
/// field otherwise, and the next key is for the pane that has the caret.
fn follow(main: &Main, tx: &mut Tx, opened: bool) {
    if opened {
        tabs_view::focus(main, tx);
    }
}

fn picker_keys(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if toggles(app, event, tx) {
        return true;
    }
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
        return false;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    match event.key {
        Key::Up | Key::Down => {
            let next = main.picker_move(event.key == Key::Down);
            tx.scroll_into_view_in(PICKER_ROWS, picker_row_key(next));
            true
        }
        Key::Enter => {
            let at = main.picker().map_or(0, |one| one.highlighted);
            if !tx.key_repeat() {
                let opened = main.picker_pick(at);
                follow(main, tx, opened);
            }
            true
        }
        Key::Escape => {
            close_picker(app, tx);
            true
        }
        _ => false,
    }
}

/// The path after a file's name, with what was found in it marked.
fn found_path(look: &Look, entry: &Entry, matched: &str, in_name: &[Range<usize>]) -> El {
    // The path marks what the name matched, not the first such letters of the folders.
    let in_path = if in_name.is_empty() {
        calls::letters(&entry.path, matched)
    } else {
        let start = entry.path.len() - calls::name(&entry.path).len();
        let moved = in_name.iter();
        moved
            .map(|range| range.start + start..range.end + start)
            .collect()
    };
    marked(look, &entry.path, &in_path)
        .font(TINY)
        .color(look.faint)
        .truncate()
        .max_w(PICKER_PATH)
}

/// A file that was found.
fn picked(look: &Look, main: &Main, index: usize) -> El {
    let shown = main.picker();
    let shown = shown.and_then(|one| Some((one, one.found.get(index)?)));
    let Some((one, entry)) = shown else {
        return el();
    };
    let paint = look.paint();
    let in_name = calls::letters(calls::name(&entry.path), &one.matched);
    let lit = index == one.highlighted && !one.pending;
    Row::new(entry.path.clone())
        .before(
            el().size(16.0, 16.0)
                .center()
                .child(file_sign(look, &entry.path)),
        )
        .words(command::words(
            paint,
            marked(look, calls::name(&entry.path), &in_name),
        ))
        .end(found_path(look, entry, &one.matched, &in_name))
        .marked(lit)
        .build(paint)
        .position_in_set(index + 1, one.found.len())
        .key(picker_row_key(index))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                let opened = main.picker_pick(index);
                follow(main, tx, opened);
            }
        })
        // After it: what takes a press is a button by itself.
        .role("option")
        // As in the palette: a pointer that rests under the list chooses nothing.
        .on_pointer_move_local(move |app: &mut App, _: PointerEvent, tx: &mut Tx| {
            match app.main_mut().filter(|_| !lit) {
                Some(main) => main.picker_point(index),
                None => tx.live_only(),
            }
        })
}

fn picker(app: &App, main: &Main, dark: bool) -> Option<El> {
    let one = main.picker()?;
    let look = app.look(dark);
    let paint = look.paint();
    let marked_row =
        (!one.pending && !one.found.is_empty()).then(|| picker_row_key(one.highlighted));
    let field = command::field(paint, &one.input, "Search files…")
        .active_descendant(marked_row)
        .on_change(picker_typed)
        .on_edit(picker_edit)
        .build(&look.kit)
        .key(PICKER_FIELD)
        .autofocus()
        .on_key_preview(picker_keys);
    let list = if one.found.is_empty() {
        let typed = !one.input.text.trim().is_empty();
        let said = if one.cwd.is_none() {
            "Open a project to search its files.".to_owned()
        } else if let Some(error) = &one.error {
            error.clone()
        } else if one.pending && typed {
            "Searching workspace files…".to_owned()
        } else if one.pending {
            "Indexing workspace files…".to_owned()
        } else if typed {
            "No matching files.".to_owned()
        } else {
            "No files found.".to_owned()
        };
        let none = command::nothing(paint, said).key("nothing");
        command::list(PICKER_ROWS, "Files", [none])
    } else {
        // The project's name stands over them.
        let key = |_: &App, at: usize| match at.checked_sub(1) {
            Some(index) => picker_row_key(index),
            None => "picker-group".to_owned(),
        };
        let row = move |app: &App, at: usize| {
            let Some(main) = app.main() else { return el() };
            match at.checked_sub(1) {
                Some(index) => picked(app.look(dark), main, index),
                None => {
                    let name = main.thread_project_name();
                    command::heading(app.look(dark).paint(), name, true).key("picker-group")
                }
            }
        };
        command::rows(PICKER_ROWS, "Files", one.found.len() + 1, key, row)
    };
    let waiting = (one.pending && !one.found.is_empty()).then(|| {
        if one.input.text.trim().is_empty() {
            "Indexing workspace files…".to_owned()
        } else {
            "Searching workspace files…".to_owned()
        }
    });
    let dialog = Command::new(
        "file-picker-backdrop",
        "file-picker",
        "File picker",
        command::held(field, PICKER_ROWS),
        list,
        close_picker,
    );
    let dialog = dialog
        .beside(keycap(look, "Esc"))
        .foot(foot(look, waiting.is_none(), waiting));
    Some(dialog.build(paint))
}

fn hit_key(index: usize) -> String {
    format!("hit-{index}")
}

fn content_edit(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.content_input() {
            Some(input) => input,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn close_search(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.close_content_search();
        composer::focus(main, tx);
    }
}

fn content_typed(app: &mut App, tx: &mut Tx) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| main.content_changed(now)) {
        tx.wake_at_unix_key(WAKE, due);
    }
}

fn content_keys(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if toggles(app, event, tx) {
        return true;
    }
    if event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift {
        return false;
    }
    let Some(main) = app.main_mut() else {
        return false;
    };
    match event.key {
        Key::Up | Key::Down => {
            let next = main.content_move(event.key == Key::Down);
            tx.scroll_into_view_in(HITS, hit_key(next));
            true
        }
        Key::Enter => {
            let at = main.content_search().map_or(0, |one| one.selected);
            if !tx.key_repeat() {
                let opened = main.content_pick(at);
                follow(main, tx, opened);
            }
            true
        }
        Key::Escape => {
            close_search(app, tx);
            true
        }
        _ => false,
    }
}

type Flip = fn(&mut Switches);

/// "Match case", "Match whole word" and "Use regular expression".
fn switches(look: &Look, now: Switches, disabled: bool) -> El {
    let all: [(&'static str, &'static str, &'static str, bool, Flip); 3] = [
        ("switch-case", "Match case", "Aa", now.case, |one| {
            one.case = !one.case;
        }),
        ("switch-word", "Match whole word", "ab|", now.word, |one| {
            one.word = !one.word;
        }),
        (
            "switch-regex",
            "Use regular expression",
            ".*",
            now.regex,
            |one| one.regex = !one.regex,
        ),
    ];
    let buttons = all.map(|(key, label, sign, on, flip)| {
        let one = el()
            .key(key)
            .role("button")
            .label(label)
            .help(label)
            .checked(on)
            .h(24.0)
            .min_w(26.0)
            .px(4.0)
            .center()
            .radius(6.0)
            .child(
                text(sign)
                    .font(TINY_MEDIUM)
                    .color(if on { look.text } else { look.muted }),
            );
        let one = if on { one.fill(look.hover) } else { one };
        if disabled {
            return one.aria_disabled(true);
        }
        one.focusable(true)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let now = app.time();
                let due = app
                    .main_mut()
                    .and_then(|main| main.content_switch(now, flip));
                if let Some(due) = due {
                    tx.wake_at_unix_key(WAKE, due);
                }
                tx.focus(SEARCH_FIELD, false);
            })
    });
    row()
        .key("switches")
        .px(2.0)
        .py(2.0)
        .gap(2.0)
        .radius(8.0)
        .border(1.0, look.line)
        .children(buttons)
}

/// What was found, as it is listed: each file with how much is in it, and under it the places.
enum Found {
    File(String, usize),
    Hit(usize),
}

impl Found {
    fn all(found: &[calls::Match]) -> Vec<Self> {
        let mut all = Vec::new();
        let mut index = 0;
        for file in found.chunk_by(|one, next| one.path == next.path) {
            all.push(Self::File(file[0].path.clone(), file.len()));
            all.extend((index..index + file.len()).map(Self::Hit));
            index += file.len();
        }
        all
    }

    fn key(&self) -> String {
        match self {
            Self::File(path, _) => format!("group:{path}"),
            Self::Hit(index) => hit_key(*index),
        }
    }
}

/// How wide the numbers of these lines are (`lineNumberWidth`).
fn number_width(look: &Look, found: &[calls::Match]) -> f32 {
    let last = found.iter().map(|one| one.line).max().unwrap_or_default();
    let digits = f32::from(u8::try_from(last.to_string().len()).unwrap_or(u8::MAX));
    HIT_NUMBER.max((digits * DIGIT * look.kit.text_size(TINY.size)).ceil())
}

/// `wide`: the column of the number. `all`: how many were found.
fn hit(look: &Look, one: &calls::Match, index: usize, lit: bool, wide: f32, all: usize) -> El {
    let paint = look.paint();
    let number = row().w(wide).justify_end().child(
        text(one.line.to_string())
            .font(TINY.mono())
            .color(look.muted),
    );
    let words = marked(look, &one.words, &one.marks)
        .font(TINY.mono())
        .color(look.text)
        .truncate()
        .min_w(0.0);
    let said = format!("{}, line {}: {}", one.path, one.line, one.words.trim());
    Row::new(said)
        .before(number)
        .words(words)
        .marked(lit)
        .build(paint)
        .position_in_set(index + 1, all)
        .key(hit_key(index))
        .focusable(true)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                let opened = main.content_pick(index);
                follow(main, tx, opened);
            }
        })
        // After it: what takes a press is a button by itself.
        .role("option")
        .on_pointer_move_local(move |app: &mut App, _: PointerEvent, tx: &mut Tx| {
            match app.main_mut().filter(|_| !lit) {
                Some(main) => main.content_point(index),
                None => tx.live_only(),
            }
        })
}

/// The file over what was found in it, and how much that is.
fn hit_file(look: &Look, path: &str, count: usize) -> El {
    let paint = look.paint();
    let folder = calls::parent(path).to_owned();
    row()
        .key(format!("group:{path}"))
        .h(HIT_FILE)
        .px(HIT_SIDE)
        .gap(HIT_SIDE)
        .items_center()
        .child(file_sign(look, path))
        .child(
            text(calls::name(path).to_owned())
                .font(TINY_MEDIUM)
                .color(look.text),
        )
        .child(
            text(folder)
                .font(TINY)
                .color(look.faint)
                .truncate()
                .min_w(0.0),
        )
        .child(el().grow(1.0))
        .child(command::small(paint, count.to_string()))
}

fn content_dialog(app: &App, main: &Main, dark: bool) -> Option<El> {
    let one = main.content_search()?;
    let look = app.look(dark);
    let project = main.thread_project_name();
    let placeholder = if one.cwd.is_some() {
        format!("Search in {project}")
    } else {
        "Search project contents…".to_owned()
    };
    let paint = look.paint();
    let found = &one.results.lines;
    let field = command::field(paint, &one.input, placeholder)
        .active_descendant((!found.is_empty()).then(|| hit_key(one.selected)))
        .on_change(content_typed)
        .on_edit(content_edit)
        .build(&look.kit)
        .key(SEARCH_FIELD)
        .autofocus()
        .on_key_preview(content_keys);
    let status = if one.pending {
        Some(("Searching…".to_owned(), look.muted))
    } else if let Some(error) = &one.error {
        Some((error.clone(), look.failed))
    } else if one.switches.regex && one.results.bad_regex {
        Some(("Invalid regular expression".to_owned(), look.failed))
    } else {
        None
    };
    let bad = one.switches.regex && one.results.bad_regex;
    let status = status.map(|(said, color)| {
        row()
            .key("status")
            .role("status")
            .label(said.clone())
            .h(36.0)
            .px(12.0)
            .items_center()
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(text(said).font(TINY).color(color))
    });
    let list = if found.is_empty() {
        let said = if one.cwd.is_none() {
            Some("Open a project to search its files.")
        } else if !one.has_query() {
            Some("Type to search across your project.")
        } else if !one.pending && one.error.is_none() && !bad {
            Some("No results found.")
        } else {
            None
        };
        let none = said.map(|said| command::nothing(paint, said).key("nothing"));
        command::list(HITS, "Results", none)
    } else {
        let wide = number_width(look, found);
        let all = Rc::new(Found::all(found));
        let keyed = Rc::clone(&all);
        let count = all.len();
        let row = move |app: &App, at: usize| {
            let look = app.look(dark);
            let index = match &all[at] {
                Found::File(path, count) => return hit_file(look, path, *count),
                Found::Hit(index) => *index,
            };
            let Some(search) = app.main().and_then(Main::content_search) else {
                return el();
            };
            let lines = &search.results.lines;
            let lit = index == search.selected;
            let one = lines.get(index);
            one.map_or_else(el, |one| hit(look, one, index, lit, wide, lines.len()))
        };
        command::rows(HITS, "Results", count, move |_, at| keyed[at].key(), row)
    };
    let count =
        (one.cwd.is_some() && one.has_query() && !one.pending && one.error.is_none() && !bad)
            .then(|| one.results.count());
    let name = if one.cwd.is_some() {
        format!("Search file contents in {project}")
    } else {
        "Search project contents".to_owned()
    };
    let dialog = Command::new(
        "content-search-backdrop",
        "content-search",
        name,
        command::held(field, HITS),
        list,
        close_search,
    );
    let dialog = dialog
        .tall()
        .beside(switches(look, one.switches, one.cwd.is_none()))
        .between(status)
        .foot(foot(look, true, count));
    Some(dialog.build(paint))
}

/// The dialog that is open, over the window.
pub fn overlay(app: &App, main: &Main, dark: bool) -> Option<El> {
    picker(app, main, dark).or_else(|| content_dialog(app, main, dark))
}

/// `filePicker.toggle`: opens "Go to file", and closes it.
pub fn toggle_picker(main: &mut Main, tx: &mut Tx) {
    if main.picker().is_some() {
        main.close_picker();
        composer::focus(main, tx);
    } else {
        main.open_picker();
        tx.focus_when_shown(PICKER_FIELD, false);
    }
}

/// `projectSearch.toggle`.
pub fn toggle_search(main: &mut Main, tx: &mut Tx) {
    if main.content_search().is_some() {
        main.close_content_search();
        composer::focus(main, tx);
    } else {
        main.open_content_search();
        tx.focus_when_shown(SEARCH_FIELD, false);
    }
}

/// The two shortcuts, also while a dialog's field has the keyboard.
fn toggles(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    let toggle = match main.shortcut(event, tx).as_deref() {
        Some("filePicker.toggle") => toggle_picker,
        Some("projectSearch.toggle") => toggle_search,
        _ => return false,
    };
    if !tx.key_repeat() {
        toggle(main, tx);
    }
    true
}
