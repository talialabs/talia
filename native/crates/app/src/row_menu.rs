//! The menu of a thread's row, at the point that was right-clicked.

use rune::{El, Tx};
use rune_kit::{Menu, MenuEntry, MenuItem};
use talia_native_client::shell::ThreadRow;
use talia_native_client::threads::actions::{self, RowAction};
use talia_native_client::threads::snooze::Preset;

use crate::app::threads::menu::{Copied, Submenu};
use crate::app::{App, Main};
use crate::{composer, sidebar, tabs_view, tidy_view};

pub const KEY: &str = "thread-menu";

pub fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((row, at, open)) = main.row_menu() else {
        return;
    };
    // On a selected row the menu is for all that are selected.
    // A tab's menu is for its thread, whatever is selected in the list.
    if !open.only_times && main.tab_menu().is_none() && main.is_picked(&row.id) {
        tidy_view::menu(app, at, open, dark, layer);
        return;
    }
    let label = if open.only_times {
        "Snooze thread".to_owned()
    } else {
        format!("Actions for {}", row.title)
    };
    let mut menu = Menu::new(KEY)
        .label(label)
        .at(at.x, at.y)
        .open(true)
        .focus_return(composer::FIELD)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_row_menu();
            }
        });
    // A tab's menu begins with what is done to the tab.
    let of_tab = !open.only_times && main.tab_menu().is_some();
    if of_tab {
        menu = tabs_view::entries(main, menu).separator();
    }
    let entries = if open.only_times {
        for preset in &open.presets {
            menu = menu.item(time_item(&row.id, preset));
        }
        menu = menu.separator().item(custom_item(&row.id));
        Vec::new()
    } else {
        actions::entries(row, app.now, main.offers())
    };
    for entry in entries {
        // It stands before "Delete", with what hands the thread on.
        if entry.action == RowAction::Delete
            && let Some(item) = crate::handoff_view::menu_item(main, row)
        {
            menu = menu.separator().item(item);
        }
        if entry.separated {
            menu = menu.separator();
        }
        let (id, action) = (row.id.clone(), entry.action);
        let words = match action {
            RowAction::RegenerateTitle if !entry.enabled => "Regenerating…",
            action => action.words(),
        };
        let item = MenuItem::new(words)
            // By its place, a press on "Delete…" would be one on the entry above it once the turn
            // ends and "Mark unread" comes in.
            .key(format!("{KEY}-{action:?}"))
            // Once is enough.
            .aria_disabled(
                !entry.enabled || action == RowAction::Delete && main.is_deleting(&row.id),
            );
        let list = match action {
            RowAction::Snooze => {
                let times = { open.presets.iter() }
                    .map(|preset| MenuEntry::item(time_item(&row.id, preset)));
                let mut times: Vec<MenuEntry> = times.collect();
                if !times.is_empty() {
                    times.push(MenuEntry::Separator);
                }
                times.push(MenuEntry::item(custom_item(&row.id)));
                Some((Submenu::Snooze, times))
            }
            RowAction::CopyOther => Some((Submenu::Copy, others(row))),
            _ => None,
        };
        if let Some((which, list)) = list {
            let item = item.submenu(list, open.open == Some(which)).on_submenu(
                move |app: &mut App, open| {
                    if let Some(main) = app.main_mut() {
                        main.show_submenu(which, open);
                    }
                },
            );
            menu = menu.item(item);
            continue;
        }
        let item = item.on_select_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                if action == RowAction::CopyLink {
                    copy(main, tx, &id, Copied::Link);
                    return;
                }
                main.row_action(&id, action);
                match action {
                    RowAction::Rename => tx.focus_when_shown(sidebar::RENAME, false),
                    // The question takes the keyboard itself.
                    RowAction::Delete => {}
                    _ => composer::focus(main, tx),
                }
            }
        });
        menu = menu.item(item);
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}

fn copy(main: &mut Main, tx: &mut Tx, thread: &str, what: Copied) {
    if let Some(text) = main.copied(thread, what) {
        tx.copy(text);
    }
    composer::focus(main, tx);
}

/// What "Copy other" holds: the thread's name first, then where it works.
fn others(row: &ThreadRow) -> Vec<MenuEntry> {
    let entry = |words: &str, what| {
        let id = row.id.clone();
        MenuEntry::item(
            MenuItem::new(words).on_select_tx(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    copy(main, tx, &id, what);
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
fn custom_item(thread: &str) -> MenuItem {
    let id = thread.to_owned();
    MenuItem::new("Custom…").on_select(move |app: &mut App| {
        let now = app.now;
        if let Some(main) = app.main_mut() {
            main.open_snooze_form(&id, now);
        }
    })
}

/// One of the times a thread can be snoozed until.
fn time_item(thread: &str, preset: &Preset) -> MenuItem {
    let (id, label, when) = (thread.to_owned(), preset.label.clone(), preset.when.clone());
    let preset = preset.clone();
    let mut item = MenuItem::new(label).on_select_tx(move |app: &mut App, tx: &mut Tx| {
        let now = app.now;
        if let Some(main) = app.main_mut() {
            main.snooze(&id, &preset, now);
            composer::focus(main, tx);
        }
    });
    if !when.is_empty() {
        item = item.shortcut(when);
    }
    item
}
