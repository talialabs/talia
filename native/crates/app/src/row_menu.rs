//! The menu of a thread's row, at the point that was right-clicked.

use rune::{El, Tx};
use rune_kit::{Menu, MenuItem};
use talia_native_client::threads::actions::{self, RowAction};

use crate::app::{App, Main};
use crate::{composer, sidebar, tabs_view};

pub const KEY: &str = "thread-menu";

pub fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((row, at)) = main.row_menu() else {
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
    let mut first = main.tab_menu().is_some();
    menu = tabs_view::entries(main, menu);
    for entry in actions::entries(row) {
        if std::mem::take(&mut first) || entry.separated {
            menu = menu.separator();
        }
        let (id, action) = (row.id.clone(), entry.action);
        let item = MenuItem::new(action.words())
            // Once is enough.
            .aria_disabled(
                !entry.enabled || action == RowAction::Delete && main.is_deleting(&row.id),
            )
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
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
