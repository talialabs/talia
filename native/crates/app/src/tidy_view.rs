//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by machine.

use std::path::PathBuf;

use rune::{Cursor, Drag, El, Key, KeyEvent, Phase, PointerPress, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuEntry, MenuItem};
use talia_native_client::tidy::{self, Several};
use talia_native_client::wire::Project;

use crate::app::notices::Notice;
use crate::app::threads::menu::{RowMenu, Submenu};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY};
use crate::{composer, icons, row_menu};

/// The list's right edge, which is dragged; twice pressed, it is as wide as it was.
#[must_use]
pub fn handle(wide: f32, window: f32) -> El {
    el().key("list-resize")
        .absolute(wide - EDGE, 0.0)
        .w(EDGE)
        .h_full()
        .role("separator")
        .label("Resize Sidebar")
        .cursor(Cursor::ResizeColumn)
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            match drag.phase {
                Phase::Down if drag.clicks == 2 => main.reset_list_width(),
                Phase::Down => drag.data = wide,
                Phase::Move => main.resize_list(drag.data + drag.dx, window),
                // A press without a drag changes nothing.
                Phase::Up if drag.dx != 0.0 => main.keep_list_width(),
                Phase::Up => {}
            }
        })
}

const EDGE: f32 = 6.0;

/// Files of the system's file manager were dropped on the list: each folder becomes a project, as
/// with `talia <folder>`, the last of them left open (`SidebarFolderDrop`).
pub fn dropped(app: &mut App, paths: &[PathBuf], tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.hold_files_over_list(false);
    }
    let (folders, files): (Vec<_>, Vec<_>) = paths.iter().partition(|path| path.is_dir());
    for folder in folders {
        let asked = match folder.to_str() {
            Some(path) => app.open_from_outside(path.to_owned(), tx),
            None => Err("talia could not read the folder's path.".to_owned()),
        };
        if let Err(why) = asked
            && let Some(main) = app.main_mut()
        {
            let name = folder.file_name().unwrap_or(folder.as_os_str());
            let said = format!("Could not add \"{}\"", name.to_string_lossy());
            main.notify(Notice::error(said).text(why));
        }
    }
    if !files.is_empty()
        && let Some(main) = app.main_mut()
    {
        let notice = Notice::info("Only folders can be added as projects");
        main.notify(notice.text("Drop files on a thread to attach them."));
    }
}

pub fn held_over(app: &mut App, over: bool, _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.hold_files_over_list(over);
    }
}

/// What the list says while files are held over it.
#[must_use]
pub fn drop_cover(look: &Look, main: &Main, wide: f32) -> Option<El> {
    if !main.files_over_list() {
        return None;
    }
    let cover = col()
        .key("folder-drop")
        .absolute(6.0, 6.0)
        .w(wide - 12.0)
        .h(96.0)
        .items_center()
        .justify_center()
        .gap(8.0)
        .radius(8.0)
        .fill(look.raised)
        .border(1.0, look.link)
        .child(icon(&icons::FOLDER_PLUS, 20.0).color(look.muted))
        .child(
            text("Drop folders to add projects")
                .font(SMALL)
                .color(look.text),
        );
    Some(cover)
}

/// "Show 25 more" under the settled threads that are listed, while there are others.
#[must_use]
pub fn show_more(look: &Look, hidden: usize) -> Option<El> {
    if hidden == 0 {
        return None;
    }
    let words = format!("Show {} more", hidden.min(tidy::SETTLED_MORE));
    let more = row()
        .key("settled-more")
        .h(32.0)
        .px(10.0)
        .items_center()
        .radius(8.0)
        .role("button")
        .focusable(true)
        .label(words.clone())
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_more_settled();
            }
        })
        .child(text(words).font(TINY).color(look.muted));
    Some(more)
}

/// The pin of a project in the filter's list. It shows under the pointer, and stays on a pinned one.
#[must_use]
pub fn project_pin(look: &Look, main: &Main, project: &Project) -> Option<El> {
    if !main.pins_projects() {
        return None;
    }
    let pinned = project.pinned_at.is_some();
    let words = if pinned {
        format!("Unpin {}", project.title)
    } else {
        format!("Pin {}", project.title)
    };
    let id = project.id.clone();
    let button = el()
        .key(format!("pin:{id}"))
        .size(22.0, 22.0)
        .radius(5.0)
        .center()
        .role("button")
        .label(words)
        .hover_fill(look.hover)
        .child(icon(&icons::PIN, 14.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_project_pin(&id);
            }
        });
    Some(if pinned {
        button
    } else {
        button.group_opacity(0.0, 1.0)
    })
}

/// A selected row: it looks and says so.
#[must_use]
pub fn marked(look: &Look, row: El, picked: bool) -> El {
    if picked {
        row.fill(look.card).hover_fill(look.card).checked(true)
    } else {
        row
    }
}

/// Escape ends the selection.
pub fn key(app: &mut App, event: &KeyEvent) -> bool {
    event.key == Key::Escape && app.main_mut().is_some_and(Main::clear_picks)
}

/// The menu of the selected threads, at the point that was right-clicked.
pub fn menu(
    app: &App,
    main: &Main,
    at: PointerPress,
    open: &RowMenu,
    dark: bool,
    layer: &mut Vec<El>,
) {
    let rows = main.picked_rows();
    let titles = main.offers().titles;
    let mut menu = Menu::new(row_menu::KEY)
        .label(format!("Actions for {} threads", rows.len()))
        .at(at.x, at.y)
        .open(true)
        .focus_return(composer::FIELD)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_row_menu();
            }
        });
    for entry in tidy::entries(&rows, app.now, titles) {
        if entry.separated {
            menu = menu.separator();
        }
        let action = entry.action;
        let item = MenuItem::new(entry.words)
            .key(format!("{}-several-{action:?}", row_menu::KEY))
            .aria_disabled(!entry.enabled);
        if action == Several::Snooze {
            let mut times: Vec<MenuEntry> = { open.presets.iter() }
                .map(|preset| {
                    let (label, when) = (preset.label.clone(), preset.when.clone());
                    let preset = preset.clone();
                    let mut item =
                        MenuItem::new(label).on_select_tx(move |app: &mut App, tx: &mut Tx| {
                            let now = app.now;
                            if let Some(main) = app.main_mut() {
                                main.snooze_several(&preset, now);
                                composer::focus(main, tx);
                            }
                        });
                    if !when.is_empty() {
                        item = item.shortcut(when);
                    }
                    MenuEntry::item(item)
                })
                .collect();
            if !times.is_empty() {
                times.push(MenuEntry::Separator);
            }
            times.push(MenuEntry::item(MenuItem::new("Custom…").on_select(
                |app: &mut App| {
                    let now = app.now;
                    if let Some(main) = app.main_mut() {
                        main.snooze_several_custom(now);
                    }
                },
            )));
            let shown = open.open == Some(Submenu::Snooze);
            menu = menu.item(
                item.submenu(times, shown)
                    .on_submenu(|app: &mut App, open| {
                        if let Some(main) = app.main_mut() {
                            main.show_submenu(Submenu::Snooze, open);
                        }
                    }),
            );
            continue;
        }
        menu = menu.item(item.on_select_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.several(action);
                // The question takes the keyboard itself.
                if action != Several::Delete {
                    composer::focus(main, tx);
                }
            }
        }));
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}
