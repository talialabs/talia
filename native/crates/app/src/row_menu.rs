//! The menu of a thread's row, at the point that was right-clicked.

use rune::{El, Tx};
use rune_kit::{Menu, MenuEntry, MenuItem};
use talia_native_client::threads::actions::{self, RowAction};
use talia_native_client::threads::snooze::Preset;

use crate::app::{App, Main};
use crate::{composer, sidebar};

pub const KEY: &str = "thread-menu";

pub fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((row, at, open)) = main.row_menu() else {
        return;
    };
    let mut menu = Menu::new(KEY)
        .label(format!("Actions for {}", row.title))
        .at(at.x, at.y)
        .open(true)
        .focus_return(composer::FIELD)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_row_menu();
            }
        });
    for entry in actions::entries(row, app.now) {
        if entry.separated {
            menu = menu.separator();
        }
        let (id, action) = (row.id.clone(), entry.action);
        let item = MenuItem::new(action.words())
            // Once is enough.
            .aria_disabled(
                !entry.enabled || action == RowAction::Delete && main.is_deleting(&row.id),
            );
        if action == RowAction::Snooze {
            let times = open.presets.iter().map(|preset| time(&row.id, preset));
            let item = item.submenu(times.collect(), open.snooze_open).on_submenu(
                |app: &mut App, open| {
                    if let Some(main) = app.main_mut() {
                        main.show_snooze_times(open);
                    }
                },
            );
            menu = menu.item(item);
            continue;
        }
        let item = item.on_select_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.row_action(&id, action);
                match action {
                    RowAction::Rename => tx.focus_when_shown(sidebar::RENAME, false),
                    // The question takes the keyboard itself.
                    RowAction::Delete => {}
                    _ => composer::focus(tx),
                }
            }
        });
        menu = menu.item(item);
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}

/// One of the times a thread can be snoozed until.
fn time(thread: &str, preset: &Preset) -> MenuEntry {
    let (id, label, when) = (thread.to_owned(), preset.label.clone(), preset.when.clone());
    let preset = preset.clone();
    let mut item = MenuItem::new(label).on_select_tx(move |app: &mut App, tx: &mut Tx| {
        let now = app.now;
        if let Some(main) = app.main_mut() {
            main.snooze(&id, &preset, now);
            composer::focus(tx);
        }
    });
    if !when.is_empty() {
        item = item.shortcut(when);
    }
    MenuEntry::item(item)
}
