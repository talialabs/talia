//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by machine.

use std::path::PathBuf;
use std::sync::Arc;

use rune::{
    Cursor, Drag, El, Key, KeyEvent, Mods, Phase, PointerPress, ScrollSpec, Tx, col, el, icon, row,
    text,
};
use rune_kit::{Menu, MenuEntry, MenuItem};
use talia_native_client::shell::short_drag::Verb;
use talia_native_client::thread_groups::Group;
use talia_native_client::settings::Machine;
use talia_native_client::tidy::{self, Pick, Several};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::list;
use talia_native_parts::menu::Row;

use crate::app::notices::Notice;
use crate::app::threads::menu::{RowMenu, Submenu};
use crate::app::tidy as tidy_state;
use crate::app::{App, Main};
use crate::look::{BODY, Look, TINY};
use crate::{composer, glance_view, icons, pane_view, row_menu, sidebar};

/// The list's right edge, which is dragged; twice pressed, it is as wide as it was.
#[must_use]
pub fn handle(look: &Look, main: &Main, wide: f32, window: f32) -> El {
    // The web app's rail: a line under the pointer, and while it is dragged.
    let line = main.edge_lit().then(|| {
        el().key("list-edge")
            .absolute(EDGE - 2.0, 0.0)
            .w(2.0)
            .h_full()
            .fill(look.sidebar_line)
    });
    el().key("list-resize")
        .absolute(wide - EDGE, 0.0)
        .w(EDGE)
        .h_full()
        .role("separator")
        .label("Resize Sidebar")
        .cursor(Cursor::ResizeColumn)
        .children(line)
        .on_hover_change(|app: &mut App, on: bool, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.point_edge(on);
            }
        })
        .on_drag(move |app: &mut App, drag: &mut Drag, _: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            main.hold_edge(!matches!(drag.phase, Phase::Up));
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
/// How high the row with the window's buttons is.
const HEADER: f32 = 52.0;

/// Files of the system's file manager were dropped on the list: each folder becomes a project, as
/// with `talia <folder>`, the last of them left open (`SidebarFolderDrop`).
pub fn dropped(app: &mut App, paths: &[PathBuf], tx: &mut Tx) {
    app.let_files_go();
    let (folders, files): (Vec<_>, Vec<_>) = paths.iter().partition(|path| path.is_dir());
    add_folders(app, &folders, tx);
    if !files.is_empty()
        && let Some(main) = app.main_mut()
    {
        let notice = Notice::info("Only folders can be added as projects");
        main.notify(notice.text("Drop files on a thread to attach them."));
    }
}

/// On a thread's row, files go to its message (`SidebarThreadRow`); folders go the list's way.
fn dropped_on_row(app: &mut App, server: &str, thread: &str, paths: &[PathBuf], tx: &mut Tx) {
    let (folders, files): (Vec<_>, Vec<_>) = paths.iter().partition(|path| path.is_dir());
    app.let_files_go();
    if !files.is_empty() {
        let files: Vec<PathBuf> = files.into_iter().cloned().collect();
        app.open_there(server, tx, |main| {
            main.open_row(thread);
            main.attach_files(&files);
        });
        composer::focus_shown(app, tx);
    }
    add_folders(app, &folders, tx);
}

fn add_folders(app: &mut App, folders: &[&PathBuf], tx: &mut Tx) {
    for folder in folders {
        match folder.to_str() {
            Some(path) => app.open_dropped_folder(path.to_owned(), tx),
            None => {
                let Some(main) = app.main_mut() else { return };
                let name = folder.file_name().unwrap_or(folder.as_os_str());
                let said = format!("Could not add \"{}\"", name.to_string_lossy());
                main.notify(Notice::error(said).text("talia could not read the folder's path."));
            }
        }
    }
}

pub fn held_over(app: &mut App, over: bool, _: &mut Tx) {
    if !over {
        app.let_files_go();
    } else if let Some(main) = app.main_mut() {
        main.hold_files_over_list(true);
    }
}

/// The filter by machine, at the foot of the list of projects (`SidebarEnvironmentFilter`): there
/// with more than one machine, or while one is filtered out.
pub(crate) fn machine_filter(app: &App, look: &Look, main: &Main) -> Option<El> {
    let known = &app.machines.known;
    let hidden = main.hidden_servers();
    let shown: Vec<&str> = { known.iter() }
        .filter(|one| !hidden.contains(&one.environment_id))
        .map(|one| one.label.as_str())
        .collect();
    let all = shown.len() == known.len();
    if known.len() <= 1 && all {
        return None;
    }
    let open = main.machines_open();
    let words = tidy::machines_label(known.len(), &shown);
    let sign = icon(&icons::CHEVRON, 14.0).color(look.muted);
    let line = Row::new(words)
        .icon(&icons::SERVER)
        .end(sign)
        .alone(look.paint())
        .key("machines-filter")
        .expanded(open)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_machines();
            }
        })
        .role("button");
    let choices = open.then(|| {
        let every = Row::check("All environments", all)
            .alone(look.paint())
            .key("machines-all")
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let hidden = if all {
                    let known = app.machines.known.iter();
                    known.map(|one| one.environment_id.clone()).collect()
                } else {
                    Vec::new()
                };
                show(app, hidden, tx);
            })
            // After it: what takes a press is a button by itself.
            .role("checkbox");
        // The pinned ones first, each part in its own order (`presentation.ts`).
        let mut ordered: Vec<_> = known.iter().collect();
        ordered.sort_by_key(|one| !main.machine_pinned(&one.environment_id));
        let each = ordered.into_iter().map(|one| {
            let id = one.environment_id.clone();
            let listed = !hidden.contains(&id);
            let screen = app.server_screen(&one.environment_id);
            let kind = screen.map_or(Machine::Server, |one| one.drawn_config().machine());
            let row = Row::check(one.label.clone(), listed).icon(glance_view::machine_sign(kind));
            // Said of the server whose data is on this machine, where the web app says it of the
            // one that sent its page. An address says as little of a forwarded port.
            let here = screen.is_some_and(|screen| screen.has_these_files());
            let row = if here { row.detail("This machine") } else { row };
            row.alone(look.paint())
                .key(format!("machine:{id}"))
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    let Some(main) = app.main() else { return };
                    let mut hidden = main.hidden_servers();
                    match hidden.iter().position(|one| *one == id) {
                        Some(at) => {
                            hidden.remove(at);
                        }
                        None => hidden.push(id.clone()),
                    }
                    show(app, hidden, tx);
                })
                .role("checkbox")
        });
        col()
            .key("machines-choices")
            .role("group")
            .label("Filter environments")
            .max_h(224.0)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(every)
            .children(each)
    });
    Some(
        col()
            .shrink()
            .min_h(0.0)
            .child(line)
            .children(choices),
    )
}

fn show(app: &mut App, hidden: Vec<String>, tx: &mut Tx) {
    // Another list is read from its start.
    tx.scroll_into_view(sidebar::LIST_TOP);
    if let Some(due) = tidy_state::show_servers(app, hidden) {
        tx.wake_at_unix_key(crate::app::find::WAKE, due);
    }
}

/// Under the words of a list that the filter by machine has emptied.
pub(crate) fn show_all(look: &Look) -> El {
    offer(
        look,
        "show-all-environments",
        "Show all environments",
        |app, tx| show(app, Vec::new(), tx),
    )
}

/// The button under the words that say why no thread is listed.
pub(crate) fn offer(
    look: &Look,
    key: &'static str,
    words: &'static str,
    then: fn(&mut App, &mut Tx),
) -> El {
    row().child(
        Button::new(words)
            .size(Size::Xs)
            .variant(Variant::Secondary)
            .build(look.paint())
            .key(key)
            .on_press(then),
    )
}

/// What the list says while files are held over it.
#[must_use]
pub fn drop_cover(look: &Look, main: &Main, wide: f32) -> Option<El> {
    if !main.files_over_list() {
        return None;
    }
    let said = col()
        .key("folder-drop")
        .w_full()
        .grow(1.0)
        .items_center()
        .justify_center()
        .gap(8.0)
        .px(16.0)
        .radius(10.0)
        .fill(look.window.alpha(0.9))
        .border(1.0, look.kit.c.bg_accent.alpha(0.7))
        .child(icon(&icons::FOLDER_PLUS, 20.0).color(look.muted))
        .child(
            text("Drop folders to add projects")
                .font(BODY)
                .color(look.text),
        );
    // Over all of the list under its header, 6 points in from each edge. It takes no press and
    // no drop: a row under it still takes its files.
    let cover = col()
        .absolute(0.0, 0.0)
        .w(wide)
        .h_full()
        .pt(HEADER + 6.0)
        .px(6.0)
        .pb(6.0)
        .inert()
        .child(said);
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
        .press_on_return()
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

/// Those of these projects whose server keeps pins.
fn pinnable(app: &App, members: &[(Arc<str>, String)]) -> Vec<(Arc<str>, String)> {
    let pins = |server: &str| {
        app.server_screen(server).is_some_and(|screen| {
            let capabilities = &screen.server_config().value()["environment"]["capabilities"];
            capabilities["projectOrganization"].as_bool() == Some(true)
        })
    };
    let kept = members.iter().filter(|(server, _)| pins(server));
    kept.cloned().collect()
}

/// What a press of that line's pin does.
pub(crate) fn toggle_pins(app: &mut App, members: &[(Arc<str>, String)]) {
    let kept = pinnable(app, members);
    let pinned = pinned(app, &kept);
    if !kept.is_empty() {
        app.pin_projects(members, !pinned);
    }
}

/// The pin of a line of the filter's list, where a server of its projects keeps pins; a press says
/// which does not. It shows under the pointer, and stays on a pinned one.
#[must_use]
pub fn project_pin(
    app: &App,
    look: &Look,
    name: &str,
    members: &[(Arc<str>, String)],
) -> Option<El> {
    let (button, pinned) = pin_button(app, look, name, members)?;
    Some(if pinned { button } else { list::over(button) })
}

/// The same for a row that says itself when it shows, and whether it is pinned.
pub(crate) fn pin_button(
    app: &App,
    look: &Look,
    name: &str,
    members: &[(Arc<str>, String)],
) -> Option<(El, bool)> {
    let kept = pinnable(app, members);
    if kept.is_empty() {
        return None;
    }
    let pinned = pinned(app, &kept);
    let words = if pinned {
        format!("Unpin {name}")
    } else {
        format!("Pin {name}")
    };
    let members = members.to_vec();
    let button = IconButton::new(&icons::PIN, words)
        .size(Square::Xs)
        .variant(Variant::GhostMuted)
        .build(look.paint())
        .key(format!("pin:{}", kept[0].1))
        // Tab reaches it; a press of the pointer leaves the caret in the search field.
        .preserve_focus_on_press(true)
        .on_press(move |app: &mut App| app.pin_projects(&members, !pinned));
    Some((button, pinned))
}

/// Whether one of these projects is pinned: its line stands first.
#[must_use]
pub fn pinned(app: &App, members: &[(Arc<str>, String)]) -> bool {
    members.iter().any(|(server, id)| {
        app.server_screen(server).is_some_and(|screen| {
            let mut projects = screen.view.shell.projects.iter();
            projects.any(|project| project.id == *id && project.pinned)
        })
    })
}

/// What a thread's row has of this area: it looks and says that it is selected, and takes files.
/// `main` is the screen of the row's server. One that a button is pulled over (`swept`) looks as if
/// it were selected.
#[must_use]
pub fn marked(
    look: &Look,
    row: El,
    main: &Main,
    (server, thread): (&Arc<str>, &str),
    swept: Option<Verb>,
) -> El {
    let picked = main.is_picked(server, thread);
    let row = if picked || swept.is_some() {
        row.fill(look.card).hover_fill(look.card)
    } else {
        row
    };
    let row = if picked { row.checked(true) } else { row };
    let (of, id) = (Arc::clone(server), thread.to_owned());
    let (on, over) = (Arc::clone(server), thread.to_owned());
    let row = row
        .on_drop_files(move |app: &mut App, paths, tx: &mut Tx| {
            dropped_on_row(app, &of, &id, paths, tx);
        })
        .on_drop_hover(move |app: &mut App, held, _: &mut Tx| {
            if let Some(main) = app.server_mut(&on) {
                main.hold_files_over_row(&over, held);
            }
        });
    if main.files_over_row() == Some(thread) {
        row.border(1.0, look.link)
    } else {
        row
    }
}

/// A press on a row. True when it selected, and is nothing else.
pub fn pressed(app: &mut App, server: &str, thread: &str, mods: Mods) -> bool {
    tidy_state::press(app, &Pick::new(server, thread), mods)
}

/// Escape ends the selection, where the list is.
pub fn key(app: &mut App, event: &KeyEvent) -> bool {
    event.key == Key::Escape
        && app
            .main_mut()
            .is_some_and(|main| !main.panes_covered() && main.clear_picks())
}

/// The groups that the selected threads can join, and a new one (`buildGroupMenuItems`).
fn join_list(groups: Vec<Group>) -> Vec<MenuEntry> {
    let mut list: Vec<MenuEntry> = { groups.into_iter() }
        .map(|group| {
            let item = MenuItem::new(group.name.clone())
                .key(format!("{}-several-group-{}", row_menu::KEY, group.id))
                .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                    tidy_state::join(app, &group);
                    composer::focus_shown(app, tx);
                });
            MenuEntry::item(item)
        })
        .collect();
    list.push(MenuEntry::Separator);
    let new = MenuItem::new("New group…")
        .key(format!("{}-several-group-new", row_menu::KEY))
        .on_select(|app: &mut App| tidy_state::several(app, Several::Group));
    list.push(MenuEntry::item(new));
    list
}

/// The menu of the selected threads, at the point that was right-clicked.
pub fn menu(
    app: &App,
    server: &Arc<str>,
    at: PointerPress,
    open: &RowMenu,
    dark: bool,
    layer: &mut Vec<El>,
) {
    let (count, entries) = tidy_state::entries(app);
    let back = (app.main()).map_or_else(String::new, |main| {
        pane_view::way_back(main, composer::FIELD)
    });
    let mut menu = Menu::new(row_menu::KEY)
        .label(format!("Actions for {count} threads"))
        .at(at.x, at.y)
        .open(true)
        .focus_return(back)
        .on_close({
            let server = Arc::clone(server);
            move |app: &mut App| {
                if let Some(main) = app.server_mut(&server) {
                    main.close_row_menu();
                }
            }
        });
    for entry in entries {
        if entry.separated {
            menu = menu.separator();
        }
        let action = entry.action;
        let item = MenuItem::new(entry.words)
            .key(format!("{}-several-{action:?}", row_menu::KEY))
            .danger(action == Several::Delete)
            .aria_disabled(!entry.enabled);
        if action == Several::Snooze {
            let mut times: Vec<MenuEntry> = { open.presets.iter() }
                .map(|preset| {
                    let (label, when) = (preset.label.clone(), preset.when.clone());
                    let preset = preset.clone();
                    let mut item =
                        MenuItem::new(label).on_select_tx(move |app: &mut App, tx: &mut Tx| {
                            let now = app.now;
                            tidy_state::snooze(app, &preset, now);
                            if let Some(main) = app.main_mut() {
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
                    tidy_state::snooze_custom(app, now);
                },
            )));
            let shown = open.open == Some(Submenu::Snooze);
            let server = Arc::clone(server);
            menu = menu.item(
                item.submenu(times, shown)
                    .on_submenu(move |app: &mut App, open| {
                        if let Some(main) = app.server_mut(&server) {
                            main.show_submenu(Submenu::Snooze, open);
                        }
                    }),
            );
            continue;
        }
        let joins = { (action == Several::Group).then(|| tidy_state::groups(app)) }.flatten();
        if let Some(groups) = joins.filter(|groups| !groups.is_empty()) {
            let shown = open.open == Some(Submenu::Group);
            let server = Arc::clone(server);
            menu = menu.item(item.submenu(join_list(groups), shown).on_submenu(
                move |app: &mut App, open| {
                    if let Some(main) = app.server_mut(&server) {
                        main.show_submenu(Submenu::Group, open);
                    }
                },
            ));
            continue;
        }
        menu = menu.item(item.on_select_tx(move |app: &mut App, tx: &mut Tx| {
            tidy_state::several(app, action);
            // The question and the window take the keyboard themselves.
            if !matches!(action, Several::Delete | Several::Group)
                && let Some(main) = app.main_mut()
            {
                composer::focus(main, tx);
            }
        }));
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}
