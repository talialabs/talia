//! The menu of a thread's row, at the point that was right-clicked.

use std::sync::Arc;

use rune::{El, Tx};
use rune_kit::{Menu, MenuEntry, MenuItem};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread_menu::{self, Item};
use talia_native_client::threads::actions::{self, RowAction};
use talia_native_client::threads::snooze::Preset;
use talia_native_client::{glance, shortcuts};

use crate::app::threads::menu::{Copied, Submenu};
use crate::app::{App, Main};
use crate::{composer, pane_view, sidebar, tidy_view};

pub const KEY: &str = "thread-menu";

pub fn view(app: &App, shown: &Main, dark: bool, layer: &mut Vec<El>) {
    // The menu of a row is on the screen of the row's server.
    let Some((server, main)) = app.screen_with(shown, |screen| screen.row_menu().is_some()) else {
        return;
    };
    let Some((row, at, open)) = main.row_menu() else {
        return;
    };
    // On a selected row the menu is for all that are selected; a tab's menu is for its thread,
    // whatever is selected in the list.
    let one = open.only_times || open.found || main.tab_menu().is_some();
    if !one && main.is_picked(&server, &row.id) {
        tidy_view::menu(app, &server, at, open, dark, layer);
        return;
    }
    let label = if open.only_times {
        "Snooze thread".to_owned()
    } else {
        format!("Actions for {}", row.title)
    };
    let of = Arc::clone(&server);
    let mut menu = Menu::new(KEY)
        .label(label)
        .at(at.x, at.y)
        .open(true)
        .focus_return(pane_view::way_back(shown, composer::FIELD))
        .on_close(move |app: &mut App| {
            if let Some(main) = app.server_mut(&of) {
                main.close_row_menu();
            }
        });
    // Another tab's menu has "Split right".
    if !open.only_times
        && main.tab_menu().is_none()
        && main.title_menu().is_none()
        && app.opens_to_the_side(&server, &row.id)
    {
        menu = menu.item(side_item(&server, &row.id)).separator();
    }
    // Into the message being written, which is on this server's screen.
    let adds = std::ptr::eq(main, shown) && main.thread_id().is_some_and(|open| open != row.id);
    let entries = if open.only_times {
        if glance::woke(row) {
            let (id, of) = (row.id.clone(), Arc::clone(&server));
            let dismiss = MenuItem::new("Dismiss Woke notification")
                .key(format!("{KEY}-dismiss-woke"))
                .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.server_mut(&of) {
                        main.dismiss_woke(&id);
                        composer::focus_shown(app, tx);
                    }
                });
            menu = menu.item(dismiss).separator();
        }
        for preset in &open.presets {
            menu = menu.item(time_item(&server, &row.id, preset));
        }
        menu = menu.separator().item(custom_item(&server, &row.id));
        Vec::new()
    } else {
        actions::entries(row, app.now, main.offers())
    };
    // What hands the thread on stands ahead of the copies.
    let copies = { entries.iter() }
        .map(|one| one.action)
        .find(|one| matches!(one, RowAction::CopyLink | RowAction::CopyOther));
    for entry in entries {
        if open.found && entry.action == RowAction::Rename {
            continue;
        }
        menu = crate::thread_menu_view::organize(menu, main, &server, row, open.open, &entry);
        // Ends the group before "Archive" and "Delete", which stand together.
        if entry.action == RowAction::Archive && adds {
            menu = menu.item(add_item(&server, &row.id));
        }
        if entry.separated {
            menu = menu.separator();
        }
        if Some(entry.action) == copies {
            let elsewhere = crate::handoff_view::menu_item(main, &server, row);
            let guest = crate::guest_share_view::menu_item(main, &server, row);
            for item in elsewhere.into_iter().chain(guest) {
                menu = menu.item(item);
            }
        }
        let (id, action) = (row.id.clone(), entry.action);
        let enabled =
            entry.enabled && !(action == RowAction::RegenerateTitle && main.retitling(row));
        let words = match action {
            RowAction::RegenerateTitle if !enabled => "Regenerating…",
            action => action.words(),
        };
        let item = MenuItem::new(words)
            .danger(action == RowAction::Delete)
            // By its place, a press on "Delete…" would be one on the entry above it once the turn
            // ends and "Mark unread" comes in.
            .key(format!("{KEY}-{action:?}"))
            // Once is enough.
            .aria_disabled(!enabled || action == RowAction::Delete && main.is_deleting(&row.id));
        if main.session_denies_operate() && thread_menu::row_requires_operate(action) {
            menu = menu.item(crate::thread_menu_view::denied(item));
            continue;
        }
        // The keys act on the open thread only, so they stand in its menu alone.
        let opened = std::ptr::eq(main, shown) && main.thread_id() == Some(row.id.as_str());
        let named = match action {
            RowAction::Pin | RowAction::Unpin => Some(Item::Pin),
            RowAction::Settle | RowAction::Unsettle => Some(Item::Settle),
            RowAction::RegenerateTitle => Some(Item::Retitle),
            _ => None,
        };
        let keys = named.filter(|_| opened).and_then(|named| {
            let all = shortcuts::rules(main.keybindings());
            thread_menu::keys(named, &all, cfg!(target_os = "macos"))
        });
        let item = match keys {
            Some(keys) => item.shortcut(keys),
            None => item,
        };
        let list = match action {
            RowAction::Snooze => {
                let times = { open.presets.iter() }
                    .map(|preset| MenuEntry::item(time_item(&server, &row.id, preset)));
                let mut times: Vec<MenuEntry> = times.collect();
                if !times.is_empty() {
                    times.push(MenuEntry::Separator);
                }
                times.push(MenuEntry::item(custom_item(&server, &row.id)));
                Some((Submenu::Snooze, times))
            }
            RowAction::CopyOther => Some((Submenu::Copy, others(&server, row))),
            _ => None,
        };
        if let Some((which, list)) = list {
            let of = Arc::clone(&server);
            let item = item.submenu(list, open.open == Some(which)).on_submenu(
                move |app: &mut App, open| {
                    if let Some(main) = app.server_mut(&of) {
                        main.show_submenu(which, open);
                    }
                },
            );
            menu = menu.item(item);
            continue;
        }
        let of = Arc::clone(&server);
        let item = item.on_select_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.server_mut(&of) {
                if action == RowAction::CopyLink {
                    copy(main, tx, &id, Copied::Link);
                    composer::focus_shown(app, tx);
                    return;
                }
                main.row_action(&id, action);
                match action {
                    RowAction::Rename => tx.focus_when_shown(sidebar::RENAME, false),
                    // The question takes the keyboard itself.
                    RowAction::Delete => {}
                    _ => composer::focus_shown(app, tx),
                }
            }
        });
        menu = menu.item(item);
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}

/// What dragging the thread to the right of the open one does.
fn side_item(server: &Arc<str>, thread: &str) -> MenuItem {
    let (server, id) = (Arc::clone(server), thread.to_owned());
    MenuItem::new("Open to the side")
        .key(format!("{KEY}-open-to-the-side"))
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.server_mut(&server) {
                main.close_row_menu();
            }
            app.open_to_the_side(&server, &id, tx);
        })
}

/// "Add to message": the thread goes with the message as a chip, as when it is dragged there.
fn add_item(server: &Arc<str>, thread: &str) -> MenuItem {
    let (server, id) = (Arc::clone(server), thread.to_owned());
    MenuItem::new("Add to message")
        .key(format!("{KEY}-add-to-message"))
        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
            app.leave_settings_for();
            if let Some(main) = app.server_mut(&server) {
                main.close_row_menu();
                main.add_to_chat(&id);
                composer::focus_shown(app, tx);
            }
        })
}

pub(crate) fn copy(main: &mut Main, tx: &mut Tx, thread: &str, what: Copied) {
    if let Some(text) = main.copied(thread, what) {
        tx.copy(text);
    }
}

/// What "Copy other" holds: the thread's name first, then where it works.
pub(crate) fn others(server: &Arc<str>, row: &ThreadRow) -> Vec<MenuEntry> {
    let entry = |words: &str, what| {
        let (server, id) = (Arc::clone(server), row.id.clone());
        MenuEntry::item(
            MenuItem::new(words).on_select_tx(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.server_mut(&server) {
                    copy(main, tx, &id, what);
                    composer::focus_shown(app, tx);
                }
            }),
        )
    };
    let mut all = vec![entry("Thread ID", Copied::ThreadId), MenuEntry::Separator];
    if row.branch.is_some() {
        all.push(entry("Branch", Copied::Branch));
    }
    all.push(entry("Path", Copied::Path));
    all
}

/// The last of the times: a day and a time, or a length, of the user's own.
pub(crate) fn custom_item(server: &Arc<str>, thread: &str) -> MenuItem {
    let (server, id) = (Arc::clone(server), thread.to_owned());
    MenuItem::new("Custom…").on_select(move |app: &mut App| {
        let now = app.now;
        if let Some(main) = app.server_mut(&server) {
            main.open_snooze_form(&id, now);
        }
    })
}

/// One of the times a thread can be snoozed until.
pub(crate) fn time_item(server: &Arc<str>, thread: &str, preset: &Preset) -> MenuItem {
    let (id, label, when) = (thread.to_owned(), preset.label.clone(), preset.when.clone());
    let server = Arc::clone(server);
    let preset = preset.clone();
    let mut item = MenuItem::new(label).on_select_tx(move |app: &mut App, tx: &mut Tx| {
        let now = app.now;
        if let Some(main) = app.server_mut(&server) {
            main.snooze(&id, &preset, now);
            composer::focus_shown(app, tx);
        }
    });
    if !when.is_empty() {
        item = item.shortcut(when);
    }
    item
}
