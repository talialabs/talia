//! Draws the menu of [`crate::app::small_menu`].

use rune::{El, PointerPress, Tx};
use rune_kit::{Menu, MenuItem};

use crate::app::{App, Main};

/// A pull request's number, which a right press copies or opens.
pub(crate) fn pull_number(words: El, number: u64, url: &str, provider: &str) -> El {
    let (url, provider) = (url.to_owned(), provider.to_owned());
    words.on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.open_pull_menu(number, &url, &provider, at);
        }
    })
}

/// The menu, pushed into `layer`.
pub fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(open) = main.small_menu() else {
        return;
    };
    let pane = open.pane;
    let mut menu = Menu::new("small-menu")
        .label(format!("Actions for {}", open.name))
        .at(open.at.x, open.at.y)
        .open(true)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_small_menu();
            }
        });
    for (index, (words, _)) in open.entries.iter().enumerate() {
        menu = menu.item(MenuItem::new(words.clone()).on_select_tx(
            move |app: &mut App, tx: &mut Tx| {
                let downloads = app.downloads.clone();
                if let Some(main) = app.main_mut() {
                    main.in_pane(pane, |main| main.take_small_entry(index, downloads, tx));
                }
            },
        ));
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}
