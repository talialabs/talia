//! The right-click menu of a link of an answer. The state is [`crate::app::link_menu`].

use rune::{El, Tx};
use rune_kit::{Menu, MenuItem};

use crate::app::link_menu::Linked;
use crate::app::{App, Main};

/// The menu, pushed into `layer`.
pub fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(open) = main.link_menu() else {
        return;
    };
    let pane = open.pane;
    let name = match &open.linked {
        Linked::Web(address) => address.clone(),
        Linked::File(target) => target.path.clone(),
    };
    let mut menu = Menu::new("link-menu")
        .label(format!("Actions for {name}"))
        .at(open.at.x, open.at.y)
        .open(true)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_link_menu();
            }
        });
    let downloads = app.downloads.is_some();
    let entries = main.link_menu_entries(downloads);
    for (entry, words) in entries {
        menu = menu.item(
            MenuItem::new(words).on_select_tx(move |app: &mut App, tx: &mut Tx| {
                let downloads = app.downloads.clone();
                if let Some(main) = app.main_mut() {
                    main.in_pane(pane, |main| main.take_link_entry(entry, downloads, tx));
                }
            }),
        );
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}
