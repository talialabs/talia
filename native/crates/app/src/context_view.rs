//! Where the things that go along with a message are picked up: the menu of a terminal
//! (`terminalContextMenuItems`).

use rune::{El, Icon, Tx};
use rune_kit::{Menu, MenuItem};

use crate::app::{App, Main};
use crate::{icons, terminal_view};

const KEY: &str = "terminal-menu";

/// The sign on a chip of the message field, where its kind has one.
pub(crate) fn chip_icon(link: &str) -> Option<&'static Icon> {
    if link.starts_with("[Assistant quote](") {
        return Some(&icons::QUOTE);
    }
    link.contains("](t3-context://v1/terminal/")
        .then_some(&icons::TERMINAL)
}

/// What an entry does.
type Act = Box<dyn Fn(&mut App, &mut Tx)>;

/// The menu of a terminal, at the point that was right-clicked.
pub fn terminal_menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(menu) = main.terminal_menu() else {
        return;
    };
    let item = |key: &str, words: &str, act: Act| {
        MenuItem::new(words)
            .key(format!("{KEY}-{key}"))
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.close_terminal_menu();
                }
                act(app, tx);
            })
    };
    let (of, selected) = (menu.terminal.clone(), menu.selected.clone());
    let none = selected.is_none();
    let add = {
        let (of, selected) = (of.clone(), selected.clone());
        Box::new(move |app: &mut App, _: &mut Tx| {
            if let (Some(main), Some(selected)) = (app.main_mut(), &selected) {
                main.add_terminal_context(&of, selected);
            }
        })
    };
    let copy = Box::new(move |_: &mut App, tx: &mut Tx| {
        if let Some(selected) = &selected {
            tx.copy(selected.clone());
        }
    });
    let paste = {
        let of = of.clone();
        Box::new(move |app: &mut App, tx: &mut Tx| terminal_view::paste(app, tx, of.clone()))
    };
    let all = {
        let of = of.clone();
        Box::new(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.terminal_select_all(&of);
            }
        })
    };
    let end = {
        let of = of.clone();
        Box::new(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.terminal_to_end(&of);
            }
        })
    };
    Menu::new(KEY)
        .label("Terminal actions")
        .at(menu.at.x, menu.at.y)
        .open(true)
        .focus_return(terminal_view::key(&of))
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_terminal_menu();
            }
        })
        .item(item("add", "Add to chat", add).aria_disabled(none))
        .item(item("copy", "Copy", copy).aria_disabled(none))
        .item(item("paste", "Paste", paste))
        .item(item("all", "Select all", all))
        .item(item("end", "Jump to latest", end))
        .build_overlay(&app.look(dark).kit, layer);
}
