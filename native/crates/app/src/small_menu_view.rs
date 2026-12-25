//! Draws the menu of [`crate::app::small_menu`].

use rune::{El, PointerPress, Tx};
use rune_kit::{Menu, MenuEntry, MenuItem};

use crate::app::small_menu::Act;
use crate::app::{App, Main};
use crate::pane_view;

/// A pull request's number, which a right press copies or opens.
pub(crate) fn pull_number(words: El, number: u64, url: &str, provider: &str) -> El {
    let (url, provider) = (url.to_owned(), provider.to_owned());
    words.on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.open_pull_menu(number, &url, &provider, at);
        }
    })
}

/// The right press of what carries a branch's name.
pub(crate) fn branch(name: &str) -> impl Fn(&mut App, PointerPress, &mut Tx) + 'static {
    let name = name.to_owned();
    move |app: &mut App, at, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.open_branch_menu(&name, at);
        }
    }
}

/// The right press of what opens a subagent or side chat.
pub(crate) fn side(thread: &str) -> impl Fn(&mut App, PointerPress, &mut Tx) + 'static {
    let thread = thread.to_owned();
    move |app: &mut App, at, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.open_side_menu(&thread, at);
        }
    }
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
    let item = |words: &str, index: usize, beside: Option<usize>| {
        MenuItem::new(words.to_owned()).on_select_tx(move |app: &mut App, tx: &mut Tx| {
            let downloads = app.downloads.clone();
            pane_view::act_in(app, pane, |app| {
                let run = { app.main_mut() }
                    .and_then(|main| main.take_small_entry(index, beside, downloads, tx));
                if let Some(run) = run {
                    run(app, tx);
                }
            });
        })
    };
    for (index, (words, act)) in open.entries.iter().enumerate() {
        let Act::Choose(choices) = act else {
            menu = menu.item(item(words, index, None));
            continue;
        };
        let choices = choices
            .iter()
            .enumerate()
            .map(|(at, (words, _))| MenuEntry::Item(Box::new(item(words, index, Some(at)))))
            .collect();
        menu = menu.item(
            MenuItem::new(words.clone())
                .submenu(choices, open.submenu)
                .on_submenu(|app: &mut App, open| {
                    if let Some(main) = app.main_mut() {
                        main.small_submenu(open);
                    }
                }),
        );
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}
