//! The remaining entries of a thread's menu: what is drawn. The menu of a thread's tab, under the
//! shown title or where a tab was right-clicked (the web app's `ChatHeader` and `PaneTabs`), what
//! the menu of a row gains, and "Move thread to project" (`ThreadWorkspaceDialog`).

use std::sync::Arc;

use rune::{Color, El, Icon, Key, KeyEvent, ScrollSpec, Tx, col, icon, row, text};
use rune_kit::{Menu, MenuEntry, MenuItem, TextInput};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread_menu::{self as rules, Entry, Item};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::thread_groups::{Asks, Grouping};
use crate::app::thread_menu::{Choice, Submenu, TitleMenu};
use crate::app::threads::menu::{Copied, Submenu as RowSubmenu};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::project_setup_view::icon as project_icon;
use crate::prose::Prose as _;
use crate::{composer, icons, navigate_view, pane_view, row_menu, tabs_view, thread_groups_view};

/// The menu under the title.
pub const KEY: &str = "title-menu";
/// The field that writes the title over.
pub const RENAME: &str = "title-rename";
const SEARCH: &str = "move-search";

/// The shown tab of a thread was pressed: its menu opens under its title, and true. False where
/// the press is the tabs' own.
pub(crate) fn press_title(app: &mut App, tx: &mut Tx, tab: &str) -> bool {
    let until = tx.clock() + tx.double_click_interval();
    let now = app.now;
    let Some(main) = app.main_mut() else {
        return false;
    };
    let Some(thread) = main.thread_of_tab(tab) else {
        return false;
    };
    // A press into the field stays in it.
    if main.title_rename().is_some_and(|one| one.thread == thread) {
        return true;
    }
    // In a second pane it takes the keyboard there too.
    main.show_tab(tab);
    main.open_title_of_tab(tab, now, until);
    true
}

/// The words of a tab: the title, the field that writes it over, and what its menu hangs under.
pub(crate) fn tab_title(look: &Look, main: &Main, tab: &str, title: El) -> El {
    let Some(thread) = main.thread_of_tab(tab) else {
        return title;
    };
    if let Some(rename) = main.title_rename().filter(|one| one.thread == thread) {
        return title_field(look, &rename.text);
    }
    let menu = main.title_menu();
    if menu.is_some_and(|(row, menu)| row.id == thread && menu.at.is_none()) {
        // By this name the menu finds where to hang.
        return row().key(format!("{KEY}-trigger")).child(title);
    }
    title
}

/// The title as a field: Return and leaving it keep the words, Escape drops them.
fn title_field(look: &Look, title: &rune::TextEdit) -> El {
    TextInput::new(title)
        .label("Thread title")
        .width(None)
        .height(22.0)
        .text_style(SMALL)
        .select_all_on_focus(true)
        .on_edit(|app: &mut App| app.field(Main::title_rename_text))
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.commit_title_rename();
                composer::focus(main, tx);
            }
        })
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape && let Some(main) = app.main_mut() {
                main.cancel_title_rename();
                composer::focus(main, tx);
            }
            escape
        })
        // Also when the window loses the focus, as a browser's field. The handler has to be the
        // field's own: one on the box around it never hears.
        .on_blur(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.commit_title_rename();
            }
        })
        .build(&look.kit)
        .prose()
        .key(RENAME)
        .fill(look.panel)
        .radius(6.0)
        .w(220.0)
}

fn sign_of(item: Item) -> Option<&'static Icon> {
    Some(match item {
        Item::NewSideChat => &icons::MESSAGES,
        Item::Find => &icons::SEARCH,
        Item::Group | Item::Ungroup => &icons::FOLDER,
        Item::NewThread => &icons::SQUARE_PEN,
        Item::Pin | Item::Unpin => &icons::PIN,
        Item::Settle | Item::Unsettle => &icons::CHECK,
        Item::Snooze | Item::Wake => &icons::CLOCK,
        Item::Rename => &icons::PENCIL,
        Item::Retitle => &icons::TURN,
        Item::Move | Item::TurnIntoProject => &icons::FOLDER,
        Item::ContinueElsewhere => &icons::SERVER,
        Item::ShareWithGuest => &icons::USER_PLUS,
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
    let server: Arc<str> = Arc::from(app.shown_server());
    let mut menu = Menu::new(KEY)
        .label(format!("Thread actions for {}", thread.title))
        .gutter(4.0)
        .open(true)
        .focus_return(pane_view::way_back(main, composer::FIELD))
        .on_close_tx(|app: &mut App, tx: &mut Tx| {
            let clock = tx.clock();
            if let Some(main) = app.main_mut() {
                main.title_menu_closed(clock);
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
    // What is done with the tab comes after "New side chat" and before the rest.
    let side = entries
        .first()
        .is_some_and(|one| one.item == Item::NewSideChat);
    let mut entries = entries.into_iter();
    if side && let Some(entry) = entries.next() {
        menu = menu.item(header_item(app, main, &server, thread, open, entry));
    }
    if main.tab_menu().is_some() {
        if side {
            menu = menu.separator();
        }
        menu = tabs_view::entries(main, menu);
        if !side {
            menu = menu.separator();
        }
    }
    for entry in entries {
        if entry.separated {
            menu = menu.separator();
        }
        menu = menu.item(header_item(app, main, &server, thread, open, entry));
    }
    menu.build_overlay(&app.look(dark).kit, layer);
}

/// An entry that this session may not press, with why.
pub(crate) fn denied(item: MenuItem) -> MenuItem {
    item.aria_disabled(true).help(rules::DENIED)
}

fn header_item(
    app: &App,
    main: &Main,
    server: &Arc<str>,
    thread: &ThreadRow,
    menu: &TitleMenu,
    entry: Entry,
) -> MenuItem {
    let item = entry.item;
    let words = match item {
        // Greyed also for a session that only reads, which asks for no title.
        Item::Retitle if main.retitling(thread) => "Regenerating…".to_owned(),
        item => rules::words(item, thread),
    };
    let mut drawn = MenuItem::new(words)
        // By its place, a press would be one on another entry once the thread's state changes.
        .key(format!("{KEY}-{item:?}"))
        .danger(item == Item::Delete)
        // Once is enough.
        .aria_disabled(!entry.enabled || item == Item::Delete && main.is_deleting(&thread.id));
    if let Some(icon) = sign_of(item) {
        drawn = drawn.icon(icon);
    }
    if main.session_denies_operate() && rules::requires_operate(item) {
        return denied(drawn);
    }
    // These keys act on the open thread only.
    if main.thread_id() == Some(thread.id.as_str()) {
        let all = main.rules();
        if let Some(keys) = rules::keys(item, &all, cfg!(target_os = "macos")) {
            drawn = drawn.shortcut(keys);
        }
    }
    if matches!(item, Item::Group | Item::Ungroup) {
        return group_item(app, main, server, thread, menu, item, drawn);
    }
    let id = thread.id.clone();
    let list = match item {
        Item::Snooze => {
            let times = { menu.presets.iter() }
                .map(|preset| MenuEntry::item(row_menu::time_item(server, &thread.id, preset)));
            let mut times: Vec<MenuEntry> = times.collect();
            if !times.is_empty() {
                times.push(MenuEntry::Separator);
            }
            times.push(MenuEntry::item(row_menu::custom_item(server, &thread.id)));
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
                                composer::focus(main, tx);
                            }
                        }),
                )
            };
            Some((
                Submenu::AutoSettle,
                vec![way("Follow settings", true), way("Never", false)],
            ))
        }
        Item::CopyOther => Some((Submenu::Copy, row_menu::others(server, thread))),
        _ => None,
    };
    if let Some((which, list)) = list {
        return drawn.submenu(list, menu.open == Some(which)).on_submenu(
            move |app: &mut App, open| {
                if let Some(main) = app.main_mut() {
                    main.show_title_submenu(which, open);
                }
            },
        );
    }
    drawn.on_select_tx(move |app: &mut App, tx: &mut Tx| {
        let Some(main) = app.main_mut() else { return };
        if item == Item::CopyLink {
            row_menu::copy(main, tx, &id, Copied::Link);
            return;
        }
        main.title_action(&id, item);
        match item {
            Item::Find => {
                navigate_view::find_in_thread(main, tx);
            }
            Item::Rename => pane_view::focus(main, tx, RENAME),
            // Their dialog takes the keyboard itself.
            Item::Delete
            | Item::Move
            | Item::ShareWithGuest
            | Item::ContinueElsewhere
            | Item::ProjectSettings => {}
            _ => composer::focus(main, tx),
        }
    })
}

/// "Add to group", "Move to group" and "Remove from group" of the menu under the title: with
/// groups to join they are listed, else the window that makes one opens (`buildGroupMenuItems`).
fn group_item(
    app: &App,
    main: &Main,
    server: &Arc<str>,
    thread: &ThreadRow,
    menu: &TitleMenu,
    item: Item,
    drawn: MenuItem,
) -> MenuItem {
    let was = thread.group.as_deref().map(|member| member.group.clone());
    let (of, id) = (Arc::clone(server), thread.id.clone());
    if item == Item::Ungroup {
        return drawn.on_select_tx(move |app: &mut App, tx: &mut Tx| {
            close(app, &of);
            app.set_group(&of, &id, None);
            composer::focus_shown(app, tx);
        });
    }
    let ask = move |mut entry: MenuItem| {
        let (of, id, was) = (of.clone(), id.clone(), was.clone());
        entry = entry.on_select_tx(move |app: &mut App, _: &mut Tx| {
            close(app, &of);
            app.ask_group(Asks::Add(vec![Grouping {
                server: Arc::clone(&of),
                thread: id.clone(),
                was: was.clone(),
            }]));
        });
        entry
    };
    let has = thread
        .group
        .as_deref()
        .map(|member| member.group.id.as_str());
    let groups = app.groups_to_join(main, &[has]);
    if groups.is_empty() {
        return ask(drawn);
    }
    let mut list: Vec<MenuEntry> = groups
        .into_iter()
        .map(|group| {
            let (of, id) = (Arc::clone(server), thread.id.clone());
            MenuEntry::item(
                MenuItem::new(group.name.clone())
                    .key(format!("{KEY}-group-{}", group.id))
                    .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                        close(app, &of);
                        app.set_group(&of, &id, Some(&group));
                        composer::focus_shown(app, tx);
                    }),
            )
        })
        .collect();
    list.push(MenuEntry::Separator);
    let new = MenuItem::new("New group…").key(format!("{KEY}-group-new"));
    list.push(MenuEntry::item(ask(new)));
    let words = if thread.group.is_some() {
        "Move to group"
    } else {
        "Add to group"
    };
    MenuItem::new(words)
        .key(format!("{KEY}-{item:?}"))
        .icon(&icons::FOLDER)
        .submenu(list, menu.open == Some(Submenu::Group))
        .on_submenu(move |app: &mut App, open| {
            if let Some(main) = app.main_mut() {
                main.show_title_submenu(Submenu::Group, open);
            }
        })
}

fn close(app: &mut App, server: &str) {
    if let Some(main) = app.server_mut(server) {
        main.close_title_menu();
    }
}

/// What puts a thread into a group, "Move to project…" and "Turn into project" in the menu of a
/// row, above its group `entry`: one entry as it is, more of them in "Organize".
pub(crate) fn organize(
    mut menu: Menu,
    main: &Main,
    server: &Arc<str>,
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
    let locked = main.session_denies_operate();
    let items = entries.iter().map(|entry| {
        let (of, id, item) = (Arc::clone(server), thread.id.clone(), entry.item);
        MenuItem::new(rules::words(item, thread))
            .key(format!("{}-{item:?}", row_menu::KEY))
            .aria_disabled(!entry.enabled)
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                let Some(main) = app.server_mut(&of) else {
                    return;
                };
                main.close_row_menu();
                main.title_action(&id, item);
                if item != Item::Move {
                    composer::focus_shown(app, tx);
                }
            })
    });
    let groups = thread_groups_view::menu_items(main, server, thread, row_menu::KEY);
    let mut items: Vec<MenuItem> = groups.into_iter().chain(items).collect();
    if locked {
        items = items.into_iter().map(denied).collect();
    }
    if items.len() < 2 {
        for item in items.drain(..) {
            menu = menu.item(item);
        }
        return menu;
    }
    let list = items.into_iter().map(MenuEntry::item).collect();
    let of = Arc::clone(server);
    let item = MenuItem::new("Organize")
        .key(format!("{}-organize", row_menu::KEY))
        .submenu(list, open == Some(RowSubmenu::Organize))
        .on_submenu(move |app: &mut App, open| {
            if let Some(main) = app.server_mut(&of) {
                main.show_submenu(RowSubmenu::Organize, open);
            }
        });
    menu.item(item)
}

/// "Move thread to project" while it is open.
pub fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    // The question is on the screen of the thread's server, shown or not.
    let Some((server, main)) = app.screen_with(main, |screen| screen.moving().is_some()) else {
        return;
    };
    let Some((thread, moving)) = main.moving() else {
        return;
    };
    let look = &app.look(dark);
    let edited = Arc::clone(&server);
    let entered = Arc::clone(&server);
    let keyed = Arc::clone(&server);
    let left = Arc::clone(&server);
    let moved = Arc::clone(&server);
    let closed = Arc::clone(&server);
    let pending = moving.pending;
    let scratch = moving.scratch;
    let (title, said, go) = if scratch {
        (
            "Continue without project",
            "This thread will continue in an empty folder. Its conversation stays here.",
            "Continue",
        )
    } else {
        (
            "Move thread to project",
            "The conversation stays with the thread. Files stay in their current folder.",
            "Move thread",
        )
    };
    let search = TextInput::new(&moving.search)
        .label("Search projects")
        .placeholder("Search projects")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(move |app: &mut App| app.text_on(&edited, Main::move_search))
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.server_mut(&entered) {
                main.submit_move();
            }
        })
        // Escape empties the search before it closes the dialog.
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let main = { event.key == Key::Escape }.then(|| app.server_mut(&keyed));
            main.flatten().is_some_and(Main::clear_move_search)
        })
        .build(&look.kit)
        .key(SEARCH)
        .autofocus();
    let chosen = main.move_chosen();
    let (projects, none) = main.move_destinations();
    let choice = |key: String, choice: Choice, sign: El, name: &str, folder: Option<&str>| {
        let on = chosen.as_ref() == Some(&choice);
        let of = Arc::clone(&server);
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
            .child(
                row().gap(6.0).items_center().child(sign).child(
                    text(name)
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .min_w(0.0)
                        .truncate(),
                ),
            )
            .children(folder.map(|folder| text(folder).font(TINY).color(look.muted).truncate()))
            .on_press(move |app: &mut App| {
                if let Some(main) = app.server_mut(&of) {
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
                project_icon::of(look, main, &project.id, 16.0),
                &project.title,
                Some(&project.workspace_root),
            )
        }))
        .children(none.then(|| {
            let sign = icon(&icons::SQUARE_DASHED, 16.0).color(look.muted);
            choice(
                "move-none".to_owned(),
                Choice::Scratch,
                sign,
                "No project",
                None,
            )
        }));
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
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(pending)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.server_mut(&left) {
                main.close_move();
                composer::focus_shown(app, tx);
            }
        })
        .key("move-cancel");
    let confirm = Button::new(if pending { "Saving…" } else { go })
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(pending || chosen.is_none())
        .build(look.paint())
        .on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.server_mut(&moved) {
                main.submit_move();
            }
        })
        .key("move-confirm");
    // With no field in it the dialog opens on its answer.
    let confirm = if scratch {
        confirm.autofocus()
    } else {
        confirm
    };
    let card = col()
        .key("move-dialog")
        .role("dialog")
        .label(title)
        .w(480.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, move |app: &mut App| {
            if let Some(main) = app.server_mut(&closed) {
                main.close_move();
            }
        })
        .child(
            col()
                .gap(4.0)
                .child(text(title).font(TITLE).color(look.text))
                .child(text(said).font(SMALL).color(look.muted).wrap()),
        )
        .children((!scratch).then_some(search))
        .children(source.filter(|_| !scratch))
        .children((!scratch).then(|| {
            if empty {
                row()
                    .key("move-empty")
                    .role("status")
                    .child(text("No matching projects.").font(SMALL).color(look.muted))
            } else {
                list
            }
        }))
        .children(moving.error.as_ref().map(|error| {
            col()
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
