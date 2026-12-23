//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by machine.

use rune::{El, Key, KeyEvent, PointerPress, Tx};
use rune_kit::{Menu, MenuEntry, MenuItem};
use talia_native_client::tidy::{self, Several};

use crate::app::threads::menu::{RowMenu, Submenu};
use crate::app::{App, Main};
use crate::look::Look;
use crate::{composer, row_menu};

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
