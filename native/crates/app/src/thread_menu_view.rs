//! The remaining entries of a thread's menu: what is drawn. The title of the open thread with the
//! menu under it (the web app's `ChatHeader`), what the menu of a row gains, and "Move thread to
//! project" (`ThreadWorkspaceDialog`).

use rune::{Color, El, Icon, Key, KeyEvent, PointerPress, ScrollSpec, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Menu, MenuEntry, MenuItem, TextInput};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread_menu::{self as rules, Entry, Item};

use crate::app::thread_menu::{Choice, Submenu};
use crate::app::threads::menu::{Copied, Submenu as RowSubmenu};
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::{composer, icons, row_menu, sidebar};

/// The menu under the title.
pub const KEY: &str = "title-menu";
/// The title of the open thread, which opens it.
const BUTTON: &str = "thread-title";
/// The field that writes the title over.
pub const RENAME: &str = "title-rename";
const SEARCH: &str = "move-search";

/// The open thread's tab: its title, which opens its menu.
pub fn tab(app: &App, main: &Main, dark: bool) -> Option<El> {
    let look = app.look(dark);
    let thread = main.thread_row()?;
    let tab = row()
        .key("tab")
        .role("heading")
        .h(36.0)
        .max_w(320.0)
        .px(10.0)
        .gap(7.0)
        .items_center()
        .corners([9.0, 9.0, 0.0, 0.0])
        .fill(look.panel);
    let badge = sidebar::badge(look, &thread.project);
    let title = text(thread.title.as_str())
        .font(SMALL_MEDIUM)
        .color(look.text)
        .truncate();
    if let Some(rename) = main.title_rename() {
        return Some(tab.child(badge).child(title_field(look, &rename.text)));
    }
    // One that is not sent yet has nothing to act on.
    if !main.has_title_menu(&thread.id) {
        return Some(tab.child(badge).child(title));
    }
    let id = thread.id.clone();
    let (pressed, right, twice) = (id.clone(), id.clone(), id);
    let button = row()
        .key(BUTTON)
        .role("button")
        .focusable(true)
        .label(format!("Thread actions for {}", thread.title))
        .gap(7.0)
        .min_w(0.0)
        .items_center()
        .child(badge)
        .child(title)
        .on_press(move |app: &mut App| {
            let now = app.now;
            if let Some(main) = app.main_mut() {
                main.open_title_menu(&pressed, None, now);
            }
        })
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            let now = app.now;
            if let Some(main) = app.main_mut() {
                main.open_title_menu(&right, Some(at), now);
            }
        })
        .on_double_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.start_title_rename(&twice);
                tx.focus_when_shown(RENAME, false);
            }
        });
    let open = main.title_menu().is_some_and(|(_, menu)| menu.at.is_none());
    let trigger = Menu::new(KEY)
        .trigger(button)
        .open(open)
        .build_trigger(&look.kit);
    Some(tab.child(trigger))
}

/// The title as a field: Return and leaving it keep the words, Escape drops them.
fn title_field(look: &Look, title: &rune::TextEdit) -> El {
    TextInput::new(title)
        .label("Thread title")
        .width(None)
        .height(22.0)
        .text_style(SMALL)
        .select_all_on_focus(true)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.title_rename_text() {
                Some(text) => text,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.commit_title_rename();
                composer::focus(tx);
            }
        })
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape && let Some(main) = app.main_mut() {
                main.cancel_title_rename();
                composer::focus(tx);
            }
            escape
        })
        .build(&look.kit)
        .key(RENAME)
        .fill(look.panel)
        .radius(6.0)
        .w(220.0)
        .on_focus_change(|app: &mut App, focused, _: &mut Tx| {
            if !focused && let Some(main) = app.main_mut() {
                main.commit_title_rename();
            }
        })
}

fn icon(item: Item) -> Option<&'static Icon> {
    Some(match item {
        Item::NewThread => &icons::SQUARE_PEN,
        Item::Pin | Item::Unpin => &icons::PIN,
        Item::Settle | Item::Unsettle => &icons::CHECK,
        Item::Snooze | Item::Wake => &icons::CLOCK,
        Item::Rename => &icons::PENCIL,
        Item::Retitle => &icons::TURN,
        Item::Move | Item::TurnIntoProject => &icons::FOLDER,
        Item::AutoSettle => &icons::ALARM,
        Item::CopyLink => &icons::MESSAGES,
        Item::CopyOther => &icons::COPY,
        Item::Archive => &icons::ARCHIVE,
        Item::Delete => &icons::TRASH,
        Item::MarkUnread | Item::ProjectSettings => return None,
    })
}

/// The menu under the title, while it is open.
pub fn menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((thread, open)) = main.title_menu() else {
        return;
    };
    let mut menu = Menu::new(KEY)
        .label(format!("Thread actions for {}", thread.title))
        .gutter(4.0)
        .open(true)
        .focus_return(composer::FIELD)
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_title_menu();
            }
        });
    if let Some(at) = open.at {
        menu = menu.at(at.x, at.y);
    }
    let mut entries = rules::header(thread, app.now, main.menu_support(thread));
    for entry in &mut entries {
        if entry.item == Item::Retitle {
            entry.enabled &= !main.retitling(thread);
        }
    }
    for entry in entries {
        if entry.separated {
            menu = menu.separator();
        }
        menu = menu.item(header_item(main, thread, open.open, open, entry));
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}

fn header_item(
    main: &Main,
    thread: &ThreadRow,
    open: Option<Submenu>,
    menu: &crate::app::thread_menu::TitleMenu,
    entry: Entry,
) -> MenuItem {
    let item = entry.item;
    let words = match item {
        Item::Retitle if !entry.enabled => "Regenerating…".to_owned(),
        item => rules::words(item, thread),
    };
    let mut drawn = MenuItem::new(words)
        // By its place, a press would be one on another entry once the thread's state changes.
        .key(format!("{KEY}-{item:?}"))
        .danger(item == Item::Delete)
        // Once is enough.
        .aria_disabled(!entry.enabled || item == Item::Delete && main.is_deleting(&thread.id));
    if let Some(icon) = icon(item) {
        drawn = drawn.icon(icon);
    }
    let id = thread.id.clone();
    let list = match item {
        Item::Snooze => {
            let times = { menu.presets.iter() }
                .map(|preset| MenuEntry::item(row_menu::time_item(&thread.id, preset)));
            let mut times: Vec<MenuEntry> = times.collect();
            if !times.is_empty() {
                times.push(MenuEntry::Separator);
            }
            times.push(MenuEntry::item(row_menu::custom_item(&thread.id)));
            Some((Submenu::Snooze, times))
        }
        Item::AutoSettle => {
            let way = |words: &str, enabled: bool| {
                let id = thread.id.clone();
                MenuEntry::item(
                    MenuItem::new(words)
                        .key(format!("{KEY}-settle-{enabled}"))
                        .radio(thread.menu.never_settles != enabled)
                        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                            if let Some(main) = app.main_mut() {
                                main.set_auto_settle(&id, enabled);
                                composer::focus(tx);
                            }
                        }),
                )
            };
            Some((
                Submenu::AutoSettle,
                vec![way("Follow settings", true), way("Never", false)],
            ))
        }
        Item::CopyOther => Some((Submenu::Copy, row_menu::others(thread))),
        _ => None,
    };
    if let Some((which, list)) = list {
        return drawn
            .submenu(list, open == Some(which))
            .on_submenu(move |app: &mut App, open| {
                if let Some(main) = app.main_mut() {
                    main.show_title_submenu(which, open);
                }
            });
    }
    drawn.on_select_tx(move |app: &mut App, tx: &mut Tx| {
        let Some(main) = app.main_mut() else { return };
        if item == Item::CopyLink {
            row_menu::copy(main, tx, &id, Copied::Link);
            return;
        }
        main.title_action(&id, item);
        match item {
            Item::Rename => tx.focus_when_shown(RENAME, false),
            // Their dialog takes the keyboard itself.
            Item::Delete | Item::Move | Item::ProjectSettings => {}
            _ => composer::focus(tx),
        }
    })
}

/// "Move to project…" and "Turn into project" in the menu of a row, above its group `entry`: one
/// entry as it is, two in "Organize".
pub(crate) fn organize(
    mut menu: Menu,
    main: &Main,
    thread: &ThreadRow,
    open: Option<RowSubmenu>,
    entry: &talia_native_client::threads::actions::Entry,
) -> Menu {
    use talia_native_client::threads::actions::RowAction;
    let next = match entry.action {
        RowAction::CopyLink => true,
        RowAction::CopyOther => !main.offers().links,
        _ => false,
    };
    if !next {
        return menu;
    }
    let entries = rules::organize(thread, main.menu_support(thread));
    let items = entries.iter().map(|entry| {
        let (id, item) = (thread.id.clone(), entry.item);
        MenuItem::new(rules::words(item, thread))
            .key(format!("{}-{item:?}", row_menu::KEY))
            .aria_disabled(!entry.enabled)
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.close_row_menu();
                    main.title_action(&id, item);
                    if item != Item::Move {
                        composer::focus(tx);
                    }
                }
            })
    });
    let mut items: Vec<MenuItem> = items.collect();
    if items.len() < 2 {
        for item in items.drain(..) {
            menu = menu.item(item);
        }
        return menu;
    }
    let list = items.into_iter().map(MenuEntry::item).collect();
    let item = MenuItem::new("Organize")
        .key(format!("{}-organize", row_menu::KEY))
        .submenu(list, open == Some(RowSubmenu::Organize))
        .on_submenu(|app: &mut App, open| {
            if let Some(main) = app.main_mut() {
                main.show_submenu(RowSubmenu::Organize, open);
            }
        });
    menu.item(item)
}

/// "Move thread to project" while it is open.
pub fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some((thread, moving)) = main.moving() else {
        return;
    };
    let look = &app.look(dark);
    let pending = moving.pending;
    let search = TextInput::new(&moving.search)
        .label("Search projects")
        .placeholder("Search projects")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.move_search() {
                Some(text) => text,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.submit_move();
            }
        })
        // Escape empties the search before it closes the dialog.
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            event.key == Key::Escape && app.main_mut().is_some_and(Main::clear_move_search)
        })
        .build(&look.kit)
        .key(SEARCH)
        .autofocus();
    let chosen = main.move_chosen();
    let (projects, none) = main.move_destinations();
    let choice = |key: String, choice: Choice, name: &str, folder: Option<&str>| {
        let on = chosen.as_ref() == Some(&choice);
        col()
            .key(key)
            .role("radio")
            .focusable(true)
            .label(name)
            .checked(on)
            .px(12.0)
            .py(9.0)
            .gap(2.0)
            .radius(8.0)
            .fill(if on { look.card } else { look.panel })
            .border(1.0, if on { look.muted } else { look.line })
            .child(text(name).font(SMALL_MEDIUM).color(look.text).truncate())
            .children(folder.map(|folder| text(folder).font(TINY).color(look.muted).truncate()))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.choose_destination(choice.clone());
                }
            })
    };
    let empty = projects.is_empty() && !none;
    let list = col()
        .key("move-list")
        .role("radiogroup")
        .label("Destination project")
        .gap(6.0)
        .max_h(260.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(projects.iter().map(|project| {
            choice(
                format!("move-{}", project.id),
                Choice::Project(project.id.clone()),
                &project.title,
                Some(&project.workspace_root),
            )
        }))
        .children(
            none.then(|| choice("move-none".to_owned(), Choice::Scratch, "No project", None)),
        );
    let source = (!thread.cwd.is_empty()).then(|| {
        col()
            .key("move-source")
            .gap(2.0)
            .child(text("Current folder").font(TINY).color(look.muted))
            .child(
                text(thread.cwd.as_str())
                    .font(SMALL)
                    .color(look.text)
                    .truncate(),
            )
    });
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Neutral)
        .disabled(pending)
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.close_move();
                composer::focus(tx);
            }
        })
        .build(&look.kit)
        .key("move-cancel");
    let confirm = Button::new(if pending { "Saving…" } else { "Move thread" })
        .variant(ButtonVariant::Contrast)
        .disabled(pending || chosen.is_none())
        .on_press(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.submit_move();
            }
        })
        .build(&look.kit)
        .key("move-confirm");
    let card = col()
        .key("move-dialog")
        .role("dialog")
        .label("Move thread to project")
        .w(480.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_move();
            }
        })
        .child(
            col()
                .gap(4.0)
                .child(text("Move thread to project").font(TITLE).color(look.text))
                .child(
                    text("The conversation stays with the thread. Files stay in their current folder.")
                        .font(SMALL)
                        .color(look.muted)
                        .wrap(),
                ),
        )
        .child(search)
        .children(source)
        .child(if empty {
            row()
                .key("move-empty")
                .role("status")
                .child(text("No matching projects.").font(SMALL).color(look.muted))
        } else {
            list
        })
        .children(moving.error.as_ref().map(|error| {
            row()
                .key("move-error")
                .role("alert")
                .child(text(error.as_str()).font(SMALL).color(look.failed).wrap())
        }))
        // By key: the list, the empty line and an error come and go above it.
        .child(
            row()
                .key("move-actions")
                .gap(8.0)
                .child(rune::el().grow(1.0))
                .child(cancel)
                .child(confirm),
        );
    layer.push(
        col()
            .key("move-question")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .px(24.0)
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}
