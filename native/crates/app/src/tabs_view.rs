//! Tabs and split panes: several threads, terminals, diffs and pages at once, kept over a restart: what is drawn.

use rune::{
    El, Key, KeyEvent, PointerPress, ScrollSpec, SurfaceFit, TextEdit, TextStyle, Tx, col, el,
    icon, row, text,
};
use rune_kit::{Menu, MenuItem, TextInput};
use talia_native_client::tabs::{Content, Direction, Tab, Where};
use talia_native_parts::button::{IconButton, Square, Variant};

use crate::app::companions::Held;
use crate::app::pages::Page;
use crate::app::right::Surface;
use crate::app::tabs::Name;
use crate::app::{App, Main};
use crate::look::{COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::palette_view::keys_of;
use crate::{
    composer, drag_view, file_icons, file_tools_view, icons, issues_view, navigate_view,
    new_thread, pages_view, pane_view, project_setup_view, strip_view, surfaces,
};

/// The list of a new tab, which has the keyboard when it opens.
pub const NEW_TAB: &str = "new-tab-list";
const MENU: &str = "tab-menu";
/// The widest a tab's title is while it is not shown, and while it is.
const TITLES: (f32, f32) = (160.0, 272.0);

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

/// [`act`], after which the keyboard goes to the tab that is in front, of whichever server.
pub(crate) fn act_there(app: &mut App, tx: &mut Tx, change: impl FnOnce(&mut Main)) {
    let server = app.shown_server().to_owned();
    app.there(&server, |main| {
        change(main);
        focus(main, tx);
    });
}

/// The same after windows have gone to another place. One that was searched in goes on so.
fn move_there(app: &mut App, tx: &mut Tx, tabs: &[String], to: Where) {
    let server = app.shown_server().to_owned();
    app.there(&server, |main| {
        main.move_windows(tabs, to);
        focus_moved(main, tx);
    });
}

/// [`focus`] for a tab that stands in another pane now: the keyboard is in the find of its side chat
/// if it was there.
pub(crate) fn focus_moved(main: &Main, tx: &mut Tx) {
    focus(main, tx);
    let searched = main.with_pane(main.keyboard_pane(), |main| {
        main.find_of(Some(main.side_shown()?))
            .map(|find| find.in_bar)
    });
    if searched.flatten() == Some(true) && !main.passes_focus() {
        tx.focus_when_shown_in(main.keyboard_key(), navigate_view::FIELD, false);
    }
}

/// The keyboard goes where the shown tab wants it.
pub fn focus(main: &Main, tx: &mut Tx) {
    // Every change of the panes comes through here.
    main.move_panes(tx);
    if main.passes_focus() {
        return;
    }
    if main.with_pane(main.keyboard_pane(), Main::on_new_tab) == Some(true) {
        tx.focus_when_shown_in(main.keyboard_key(), NEW_TAB, false);
    } else {
        composer::focus(main, tx);
    }
}

/// The row over a pane, with its tabs. That of an upper one is a part of the window's bar.
pub fn top(app: &App, main: &Main, dark: bool) -> El {
    row()
        .h(pages_view::bar(main))
        .items_end()
        .pl(main.under_rail())
        .pr(main.under_corner())
        .window_drag()
        .children(strip(app, main, dark))
}

/// The tabs over the thread, and "+".
fn strip(app: &App, main: &Main, dark: bool) -> Option<El> {
    let look = app.look(dark);
    let pane = main.tab_pane()?;
    let tabs = pane.tabs.iter().map(|one| {
        let shown = pane.active.as_ref() == Some(&one.id);
        // What a tab says is known to its server.
        let server = main.server_of(one).unwrap_or(app.shown_server());
        let drawn = match app.server_screen(server) {
            Some(of) => app.drawn_in(server, || tab(look, main, of, one, shown)),
            None => tab(look, main, main, one, shown),
        };
        drag_view::tab(look, main, &one.id, drawn)
    });
    let add = IconButton::new(&icons::PLUS, "New tab")
        .size(Square::Xs)
        .variant(Variant::GhostMuted)
        .help("New tab")
        .build(look.paint())
        .key("new-tab")
        .mb(6.0)
        .ml(8.0)
        .on_press(|app: &mut App, tx: &mut Tx| {
            act_there(app, tx, Main::add_tab);
        });
    let actions = match main.surface() {
        Some(Surface::Side(thread))
            if main.side_chat(thread).is_some() && !main.side_is_agent(thread) =>
        {
            Some(crate::forks_view::side_actions(look, main, thread))
        }
        _ => None,
    };
    let drawn = row()
        .key("tab-strip")
        .grow(1.0)
        .min_w(0.0)
        .items_end()
        .child(strip_view::row_of(look, main, tabs.collect()))
        .child(drag_view::plus(main, add))
        .children(out_of_panel(look, main))
        .children(actions);
    Some(strip_view::wheels(drawn))
}

/// On top of the side panel: what it shows becomes a tab beside the conversation.
fn out_of_panel(look: &Look, main: &Main) -> Option<El> {
    if !main.is_side_pane() {
        return None;
    }
    let tab = main.tab_pane()?.active.clone()?;
    let words = "Move to tab";
    Some(
        IconButton::new(&icons::APP_WINDOW, words)
            .size(Square::Xs)
            .variant(Variant::GhostMuted)
            .help(words)
            .build(look.paint())
            .key("to-tab")
            .press_on_return()
            .mb(6.0)
            .ml(4.0)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let tab = tab.clone();
                move_there(app, tx, &[tab], Where::Tabs);
            }),
    )
}

/// On the shown tab of a window of a thread: it goes to the side panel.
fn into_panel(look: &Look, tab: &str) -> El {
    let (id, words) = (tab.to_owned(), "Move to side panel");
    IconButton::new(&icons::PANEL_RIGHT, words)
        .size(Square::Micro)
        .variant(Variant::GhostMuted)
        .icon_size(14.0)
        .help(words)
        .build(look.paint())
        .key("to-panel")
        // The tab is the stop of the keyboard, and its menu has the same.
        .focusable(false)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            let id = id.clone();
            move_there(app, tx, &[id], Where::Panel);
        })
}

/// What a tab shows before its title.
pub fn sign(look: &Look, main: &Main, tab: &Tab, name: &Name) -> El {
    let held = main.held_of(tab);
    match name.project_id {
        _ if let Content::Page { kind, .. } = &tab.content => {
            let sign = Page::of(*kind).map(pages_view::sign);
            el().children(sign.map(|sign| icon(sign, 14.0).color(look.muted)))
        }
        // As its row says it (`IssueSurfaceIcon`).
        _ if let Some(Surface::Issue { id, .. }) = held.as_ref().map(|held| &held.surface) => {
            main.sees_issue_of(id);
            let state = main.issue_state(id);
            let (sign, color) = state.map_or((&icons::CIRCLE_DOT, look.muted), |state| {
                issues_view::state_sign(look, state)
            });
            icon(sign, 14.0).color(color).key(sign.name)
        }
        _ if tab.content.is_launcher() => icon(&icons::SQUARE_DASHED, 14.0).color(look.muted),
        _ if held.is_some() => {
            let sign = held.as_ref().map(|held| match &held.surface {
                Surface::Side(thread) if main.side_is_agent(thread) => &icons::AGENT,
                surface => surfaces::sign(surface),
            });
            // A web page's tab has its site's icon.
            let site = held.as_ref().and_then(|held| match &held.surface {
                Surface::Browser(id) => look.icons.site(&main.browser_tab(id)?.url),
                _ => None,
            });
            let kind = held.as_ref().and_then(|held| match &held.surface {
                Surface::File(path) => file_icons::of_path(path, look.kit.dark),
                _ => None,
            });
            match (site, kind) {
                (Some(picture), _) => el()
                    .key("site-icon")
                    .size(14.0, 14.0)
                    .radius(3.0)
                    .pixels_fit(&picture, SurfaceFit::Fit),
                (None, Some(kind)) => kind,
                (None, None) => el().children(sign.map(|sign| icon(sign, 14.0).color(look.muted))),
            }
        }
        _ if name.draft => icon(&icons::SQUARE_PEN, 14.0).color(look.muted),
        Some(project) => project_setup_view::icon::of(look, main, project, 16.0),
        None => el(),
    }
}

/// A tab of server `of` in a pane of `main`. Its sign gives way to a cross under the pointer, as in
/// the web app.
fn tab(look: &Look, main: &Main, of: &Main, tab: &Tab, shown: bool) -> El {
    let name = of.tab_name(tab);
    let held = of.held_of(tab);
    let preview = held.as_ref().is_some_and(|held| of.is_preview(held));
    let sign = sign(look, of, tab, &name);
    // Its fields are its server's, whichever pane it stands in.
    let server = main.server_of(tab).map(str::to_owned);
    let own = |title: El| match &server {
        Some(server) if !std::ptr::eq(main, of) => pane_view::own_machine(server, title),
        _ => title,
    };
    let closes = main.can_close_tab(&tab.id);
    let hides = if closes { 0.0 } else { 1.0 };
    let id = tab.id.clone();
    let cross = closes.then(|| {
        IconButton::new(&icons::CLOSE, format!("Close {}", name.title))
            .size(Square::Tiny)
            .variant(Variant::GhostMuted)
            .icon_size(12.0)
            .build(look.paint())
            .key("close")
            // The web app's own cross of a tab has this corner.
            .radius(4.0)
            .absolute(0.0, 0.0)
            .group_opacity(0.0, 1.0)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                act_there(app, tx, |main| main.close_tab_or_picked(&id));
            })
    });
    // Of several panes only the one with the keyboard has strong tabs.
    let ink = match (main.is_front() && !main.beside.behind, shown) {
        (true, true) => look.text,
        (true, false) | (false, true) => look.muted,
        (false, false) => look.faint,
    };
    let font: TextStyle = if preview {
        SMALL_MEDIUM.italic()
    } else {
        SMALL_MEDIUM
    };
    let face = row()
        .key(if shown { "tab" } else { "other" })
        .h(36.0)
        .px(10.0)
        .gap(7.0)
        .items_center()
        .corners([9.0, 9.0, 0.0, 0.0])
        .child(
            el().size(16.0, 16.0)
                .child(
                    el().absolute(0.0, 0.0)
                        .size(16.0, 16.0)
                        .center()
                        .group_opacity(1.0, hides)
                        .child(sign),
                )
                .children(cross),
        )
        .child(own(match of.renaming_device(&tab.id) {
            Some(renaming) => device_name_field(look, &renaming.text),
            None => crate::thread_menu_view::tab_title(
                look,
                of,
                &tab.id,
                text(name.title.clone().into_owned())
                    .font(font)
                    .color(ink)
                    .max_w(if shown { TITLES.1 } else { TITLES.0 })
                    .truncate(),
            ),
        }))
        .children({ held.as_ref() }.and_then(|held| file_tools_view::mark(look, of, held)))
        .children({
            let stands = main.window_stands(&tab.id).filter(|_| shown);
            let moves = stands.is_some_and(|stands| stands != Where::Panel);
            (moves && !tab.content.is_launcher()).then(|| into_panel(look, &tab.id))
        });
    let [show, keep, close, menu] = std::array::from_fn(|_| tab.id.clone());
    row()
        .key(strip_view::tab_key(&tab.id))
        .role("tab")
        .focusable(true)
        .label(name.title.clone().into_owned())
        .a11y_selected(shown)
        .hover_group()
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if !(shown && crate::thread_menu_view::press_title(app, tx, &show)) {
                act_there(app, tx, |main| main.show_tab(&show));
            }
        })
        .on_double_press(move |app: &mut App, tx: &mut Tx| {
            let mut renames = false;
            act(app, |main| {
                renames = main.rename_device_tab(&keep);
                main.keep_tab(&keep);
            });
            if renames {
                tx.focus_when_shown("device-rename", false);
            }
        })
        .on_middle_press(move |app: &mut App, tx: &mut Tx| {
            act_there(app, tx, |main| main.close_tab(&close));
        })
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            // On the screen of the tab's server, as the menu of a thread's row.
            let pane = app.shown_server().to_owned();
            let of = app.main().and_then(|main| main.owner_of(&menu));
            let of = of.filter(|of| app.has_screen(of)).unwrap_or(pane);
            app.row_menu_on(&of, |main, now| main.open_tab_menu(&menu, at, now));
        })
        .help(with_status(
            of,
            held.as_ref(),
            match (preview, name.project) {
                (true, Some(project)) => {
                    format!("{project} / {}\nDouble-click to keep open", name.title)
                }
                (_, Some(project)) => format!("{project} / {}", name.title),
                _ => name.title.clone().into_owned(),
            },
        ))
        .child(if shown {
            strip_view::shown(&tab.id, face.fill(look.panel))
        } else {
            face
        })
}

/// The words of a tab, with what a terminal's tab says of its shells.
fn with_status(main: &Main, held: Option<&Held>, mut words: String) -> String {
    if let Some(Held { thread, surface }) = held
        && let Surface::Terminal(tab) = surface
    {
        words.push('\n');
        words.push_str(main.terminal_tab_status(thread, tab));
    }
    words
}

/// A device tab's name as a field: Return and leaving it keep the words, Escape drops them.
fn device_name_field(look: &Look, name: &TextEdit) -> El {
    TextInput::new(name)
        .label("Device tab name")
        .width(None)
        .height(22.0)
        .text_style(SMALL)
        .select_all_on_focus(true)
        .on_edit(|app: &mut App| app.field(Main::device_name_text))
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.commit_device_rename();
            }
        })
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape && let Some(main) = app.main_mut() {
                main.cancel_device_rename();
            }
            escape
        })
        .on_blur(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.commit_device_rename();
            }
        })
        .build(&look.kit)
        .key("device-rename")
        .fill(look.panel)
        .radius(6.0)
        .w(120.0)
        .autofocus()
}

/// What the menu of a thread begins with when it is its tab's: what the tab shows offers its own,
/// then what is done with the tab (`showLayoutTabMenu`).
pub fn entries(main: &Main, menu: Menu) -> Menu {
    let Some((tab, _)) = main.tab_menu() else {
        return menu;
    };
    let [keep, close, others, fill] = std::array::from_fn(|_| tab.id.clone());
    let held = main.held_of(tab);
    let preview = held.as_ref().is_some_and(|held| main.is_preview(held));
    let keep = MenuItem::new("Keep open").key("tab-keep").on_select_tx(
        move |app: &mut App, _: &mut Tx| {
            act(app, |main| main.keep_tab(&keep));
        },
    );
    let mut keep = Some(keep);
    let mut menu = menu;
    // What is shown in the tab has these; a chat and a launcher have none.
    let mut own = false;
    match held.as_ref().map(|held| &held.surface) {
        Some(Surface::Side(thread)) => {
            let (id, thread) = (tab.id.clone(), thread.clone());
            own = true;
            menu = menu.item(
                MenuItem::new("Open in main view")
                    .key("tab-main-view")
                    .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                        act_there(app, tx, |main| main.tab_to_main_view(&id, &thread));
                    }),
            );
        }
        _ if preview => {
            own = true;
            if let Some(keep) = keep.take() {
                menu = menu.item(keep);
            }
        }
        _ => {}
    }
    match held.as_ref().map(|held| &held.surface) {
        Some(Surface::Device(Some(_))) => {
            let id = tab.id.clone();
            own = true;
            menu = menu.item(MenuItem::new("Rename").key("tab-rename").on_select_tx(
                move |app: &mut App, tx: &mut Tx| {
                    act_there(app, tx, |main| {
                        main.close_tab_menu();
                        main.show_tab(&id);
                        main.rename_device_tab(&id);
                    });
                    tx.focus_when_shown("device-rename", false);
                },
            ));
        }
        Some(Surface::Browser(page)) if main.browser_supported() => {
            let page = page.clone();
            let thread = held.as_ref().map(|held| held.thread.clone());
            own = true;
            menu = menu.item(
                MenuItem::new("Duplicate")
                    .key("tab-duplicate")
                    .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                        let Some(thread) = &thread else { return };
                        act_there(app, tx, |main| main.duplicate_browser_tab(thread, &page));
                    }),
            );
        }
        Some(Surface::File(path)) => {
            let thread = held.as_ref().map(|held| held.thread.clone());
            if let Some(whole) = main.path_of(thread.as_deref(), path) {
                own = true;
                menu = menu.item(
                    MenuItem::new("Copy path")
                        .key("tab-copy-path")
                        .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                            tx.copy(whole.clone());
                            act(app, Main::close_tab_menu);
                        }),
                );
            }
        }
        _ => {}
    }
    if own {
        menu = menu.separator();
    }
    // A window goes to where the other ones of its thread are; beside a conversation comes another.
    if let Some(stands) = main.window_stands(&tab.id) {
        for (to, words) in [
            (Where::Panel, "Move to side panel"),
            (Where::Tabs, "Move to tab"),
            (Where::Below, "Move below the chat"),
        ] {
            if to == stands {
                continue;
            }
            let id = tab.id.clone();
            menu = menu.item(MenuItem::new(words).on_select_tx(
                move |app: &mut App, tx: &mut Tx| {
                    move_there(app, tx, std::slice::from_ref(&id), to);
                },
            ));
        }
    } else {
        for (side, words) in [
            (Direction::Right, "Split right"),
            (Direction::Down, "Split down"),
        ] {
            menu = menu.item(MenuItem::new(words).on_select_tx(
                move |app: &mut App, tx: &mut Tx| {
                    act_there(app, tx, |main| main.new_pane(side));
                },
            ));
        }
    }
    let pane = main.layout_pane_of(&tab.id);
    let siblings = pane.is_some_and(|pane| pane.tabs.len() > 1);
    if main.splits() {
        // The menu is of any tab of the pane, and the one that fills has the keyboard.
        let shown = pane.and_then(|pane| pane.active.as_ref()) == Some(&tab.id);
        let filled = shown && main.is_filled();
        let words = if filled {
            "Show every pane"
        } else {
            "Fill the window"
        };
        menu = menu.item(
            MenuItem::new(words).on_select_tx(move |app: &mut App, tx: &mut Tx| {
                act_there(app, tx, |main| {
                    main.show_tab(&fill);
                    main.fill(!filled);
                });
            }),
        );
    }
    // Of the picked tabs, all together and not the one.
    if main.is_tab_picked(&tab.id) {
        menu = menu
            .separator()
            .item(MenuItem::new("Close selected tabs").on_select_tx(
                |app: &mut App, tx: &mut Tx| {
                    act_there(app, tx, |main| {
                        main.close_picked();
                    });
                },
            ));
    } else if main.can_close_tab(&tab.id) {
        menu = menu.separator().item(MenuItem::new("Close").on_select_tx(
            move |app: &mut App, tx: &mut Tx| {
                act_there(app, tx, |main| main.close_tab(&close));
            },
        ));
    }
    if siblings {
        menu = menu.item(MenuItem::new("Close others").on_select_tx(
            move |app: &mut App, tx: &mut Tx| {
                act_there(app, tx, |main| main.close_other_tabs(&others));
            },
        ));
    }
    menu
}

/// The menu of a tab, with that of its thread where it has one, on the server the tab is of.
pub fn menu(app: &App, shown: &Main, dark: bool, layer: &mut Vec<El>) {
    let up = |main: &Main| main.tab_menu().is_some() || main.title_menu().is_some();
    let Some((server, main)) = app.screen_with(shown, up) else {
        return;
    };
    let mut drawn = Vec::new();
    app.drawn_in(&server, || {
        crate::thread_menu_view::menu(app, main, dark, &mut drawn);
        of_tab(app, main, dark, &mut drawn);
    });
    if *server == *app.fronted() {
        layer.append(&mut drawn);
    } else {
        let drawn = drawn.into_iter();
        layer.extend(drawn.map(|menu| pane_view::own_machine(&server, menu)));
    }
}

/// That of a tab that is no thread of the list.
fn of_tab(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let other = main.row_menu().is_none() && main.title_menu().is_none();
    let Some((tab, at)) = main.tab_menu().filter(|_| other) else {
        return;
    };
    let menu = Menu::new(MENU)
        .label(format!("Actions for {}", main.tab_name(tab).title))
        .at(at.x, at.y)
        .open(true)
        .focus_return(pane_view::way_back(main, composer::FIELD))
        .on_close(|app: &mut App| act(app, Main::close_tab_menu));
    entries(main, menu).build_overlay(&app.look(dark).kit, layer);
}

/// A pane that shows something of a thread instead of its conversation, `wide` points across.
pub fn held(app: &App, main: &Main, dark: bool, held: &Held, wide: f32) -> El {
    let look = app.look(dark);
    let panel = col()
        .key(surfaces::PANEL)
        .grow(1.0)
        .min_h(0.0)
        .fill(look.panel)
        .corners(corners(main))
        .clip_rounded(12.0)
        .child(surfaces::body(app, main, dark, &held.surface, wide));
    // A terminal takes the keyboard itself.
    let panel = match held.surface {
        Surface::Terminal(_) => panel,
        _ => panel
            .role("region")
            .label(held.surface.title())
            .focusable(true),
    };
    col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .pr(8.0)
        .pb(8.0)
        .child(top(app, main, dark))
        .child(panel)
        .children(surfaces::over(app, main, dark, &held.surface, wide))
}

/// The widest the rows of a new tab become, and those of the empty side pane.
const ROWS: (f32, f32) = (440.0, 320.0);

/// The empty side pane of a thread: only what can be opened there, in the middle.
fn empty_panel(app: &App, main: &Main, dark: bool) -> Option<El> {
    main.empty_panel_of()?;
    let look = app.look(dark);
    let (rows, mut keys) = surfaces::empty_panel(look, main)?;
    keys.extend(pages(main).map(|page| vec![page_key(page)]));
    let list = listed(NewTab::Panel, keys)
        .pt(24.0)
        .pb(24.0 + 44.0)
        .children(rows)
        .child(el().mx(10.0).my(4.0).h(1.0).fill(look.line))
        .children(pages(main).map(|page| page_line(look, main, page)));
    // What is around the list is as high above it as below, and goes where there is no room.
    let around = || el().grow(1.0);
    let body = vec![around(), list, around()];
    Some(under_tabs(app, main, dark, body))
}

/// The pages of the server that a new tab offers.
fn pages(main: &Main) -> impl Iterator<Item = Page> {
    let all = Page::TABS.into_iter();
    all.filter(|&page| pages_view::available(main, page))
}

fn page_key(page: Page) -> String {
    format!("start-page:{}", page.title())
}

fn page_line(look: &Look, main: &Main, page: Page) -> El {
    let name = match page {
        Page::Pulls => "All pull requests",
        Page::Issues => "All issues",
        _ => page.title(),
    };
    let sign = icon(pages_view::sign(page), 16.0).color(look.muted);
    let drawn = line(look, page_key(page), name)
        .child(el().size(16.0, 16.0).center().child(sign))
        .child(words(look, name))
        .child(el().grow(1.0));
    let open = move |app: &mut App, turned: bool, tx: &mut Tx| {
        act_there(app, tx, |main| {
            let open = |main: &mut Main| main.open_page_from_launcher(page);
            surfaces::in_launcher(main, turned, open);
        });
    };
    if main.launcher_thread().is_some() {
        surfaces::opens(look, main, drawn, None, open)
    } else {
        drawn.on_press(move |app: &mut App, tx: &mut Tx| open(app, false, tx))
    }
}

/// Which of the two lists a new tab has.
#[derive(Clone, Copy, PartialEq, Eq)]
enum NewTab {
    Whole,
    Panel,
}

/// The list of a new tab, which takes the keyboard, so that Escape closes the tab again. `keys`:
/// its rows as they stand, for the arrow keys.
fn listed(which: NewTab, keys: Vec<Vec<String>>) -> El {
    let (label, wide) = match which {
        NewTab::Whole => ("New tab", ROWS.0),
        NewTab::Panel => ("Open a surface", ROWS.1),
    };
    col()
        .key(NEW_TAB)
        .role("group")
        .label(label)
        .focusable(true)
        .w_full()
        .max_w(wide)
        .gap(2.0)
        .on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let next = surfaces::neighbour(&keys, tx.focused(), event).map(str::to_owned);
            let there = next.is_some();
            if let (Some(next), Some(main)) = (next, app.main()) {
                pane_view::focus_now(main, tx, &next, true);
                tx.scroll_into_view_in(main.pane_key(), next);
            }
            there
        })
}

/// What a new tab shows, under the pane's tabs.
fn under_tabs(app: &App, main: &Main, dark: bool, body: Vec<El>) -> El {
    col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .pr(8.0)
        .pb(8.0)
        .child(top(app, main, dark))
        .child(
            col()
                .key("panel")
                .role("main")
                .grow(1.0)
                .min_h(0.0)
                .corners(corners(main))
                .fill(app.look(dark).panel)
                .clip_rounded(12.0)
                .items_center()
                .px(COLUMN_PAD)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(body),
        )
}

/// A new tab: what can be opened of its thread. A side with no thread yet has the projects one can
/// be started in instead (`NewTabLauncher`).
pub fn new_tab(app: &App, main: &Main, dark: bool, wide: f32) -> El {
    if let Some(panel) = empty_panel(app, main, dark) {
        return panel;
    }
    let look = app.look(dark);
    if main.launcher_thread().is_some() {
        let room = (wide - 2.0 * COLUMN_PAD).min(ROWS.0);
        let (launcher, cells) = surfaces::launcher(look, main, room).unzip();
        let mut keys = cells.unwrap_or_default();
        keys.extend(pages(main).map(|page| vec![page_key(page)]));
        let list = listed(NewTab::Whole, keys)
            .py(24.0)
            .children(launcher)
            .child(el().mx(10.0).my(4.0).h(1.0).fill(look.line))
            .children(pages(main).map(|page| page_line(look, main, page)));
        return under_tabs(app, main, dark, vec![list]);
    }
    // The folder of the threads without a project is no project of its own: "No project" is.
    let startable: Vec<_> = (main.pickable_projects().into_iter())
        .filter(|project| !main.is_scratch(project))
        .collect();
    let offers_none = main.can_start_without_project();
    // Its rows as they stand, for the arrow keys.
    let mut keys: Vec<Vec<String>> = (startable.iter())
        .map(|project| vec![format!("start:{}", project.id)])
        .collect();
    keys.extend(offers_none.then(|| vec!["start-none".to_owned()]));
    keys.extend(pages(main).map(|page| vec![page_key(page)]));
    keys.push(vec!["start-add".to_owned()]);
    let here = main.thread_row().map(|row| row.project_id.clone());
    let projects = startable.into_iter().map(|project| {
        let id = project.id.clone();
        let button = line(look, format!("start:{}", project.id), &project.title);
        let button = if here.as_ref() == Some(&project.id) {
            button.fill(look.card)
        } else {
            button
        };
        button
            .child(project_setup_view::icon::of(look, main, &project.id, 16.0))
            .child(words(look, &project.title))
            .child(
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .justify_end()
                    .child(new_thread::folder(look, &project.workspace_root)),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| {
                act_there(app, tx, |main| main.new_thread_in(&id));
            })
    });
    let none = offers_none.then(|| {
        let thread = main.thread_row().map(|row| row.project_id.as_str());
        let mut projects = main.view.shell.projects.iter();
        let scratch = projects.any(|one| Some(one.id.as_str()) == thread && main.is_scratch(one));
        let button = line(look, "start-none".to_owned(), "No project");
        let button = if scratch {
            button.fill(look.card)
        } else {
            button
        };
        let hint = keys_of(main, "chat.newWithoutProject");
        button
            .child(
                el().size(16.0, 16.0)
                    .center()
                    .child(icon(&icons::SQUARE_DASHED, 16.0).color(look.muted)),
            )
            .child(words(look, "No project"))
            .child(el().grow(1.0))
            .children(hint.map(|hint| text(hint).font(TINY).color(look.muted)))
            .on_press(|app: &mut App, tx: &mut Tx| {
                act_there(app, tx, |main| {
                    main.new_without_project();
                });
            })
    });
    let add = line(look, "start-add".to_owned(), "Add project")
        .child(
            el().size(16.0, 16.0)
                .center()
                .child(icon(&icons::FOLDER, 16.0).color(look.muted)),
        )
        .child(words(look, "Add project"))
        .on_press(App::add_project);
    let list = listed(NewTab::Whole, keys)
        .py(24.0)
        .child(
            col().px(10.0).pb(4.0).child(
                text("Choose a thread in the list, or start one in")
                    .font(TINY)
                    .color(look.muted)
                    .wrap(),
            ),
        )
        .children(projects)
        .children(none)
        .child(el().mx(10.0).my(4.0).h(1.0).fill(look.line))
        .children(pages(main).map(|page| page_line(look, main, page)))
        .child(el().mx(10.0).my(4.0).h(1.0).fill(look.line))
        .child(add);
    under_tabs(app, main, dark, vec![list])
}

/// The corners of what the tabs stand on: the shown tab, if it is the first, goes on into it.
#[must_use]
pub fn corners(main: &Main) -> [f32; 4] {
    let first = main
        .tab_pane()
        .is_some_and(|pane| pane.tabs.first().map(|tab| &tab.id) == pane.active.as_ref());
    [if first { 0.0 } else { 12.0 }, 12.0, 12.0, 12.0]
}

fn line(look: &Look, key: String, name: &str) -> El {
    row()
        .key(key)
        .role("button")
        .press_on_return()
        .focusable(true)
        .label(name.to_owned())
        .h(34.0)
        .px(10.0)
        .gap(10.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
}

fn words(look: &Look, name: &str) -> El {
    text(name.to_owned())
        .font(SMALL_MEDIUM)
        .color(look.text)
        .truncate()
}

/// A new tab in a pane of its own: `mod+\\`.
pub fn split(main: &mut Main, tx: &mut Tx, side: Direction) -> bool {
    main.new_pane(side);
    focus(main, tx);
    true
}

/// The keyboard goes to the pane beside, above or below.
pub fn go(main: &mut Main, tx: &mut Tx, direction: Direction) -> bool {
    if main.go_to_pane(direction) {
        focus(main, tx);
    }
    // Also at the edge: the keys mean nothing else.
    true
}

/// `mod+alt+f`: the pane with the keyboard fills the window, or every pane is shown again.
pub fn fill(main: &mut Main, _: &mut Tx) -> bool {
    main.fill(!main.is_filled());
    true
}

/// `mod+w`: the shown tab.
pub fn close(main: &mut Main, tx: &mut Tx) -> bool {
    let done = main.close_shown_tab();
    if done {
        focus(main, tx);
    }
    done
}

pub fn new(main: &mut Main, tx: &mut Tx) -> bool {
    main.new_tab();
    focus(main, tx);
    true
}

pub fn step(main: &mut Main, tx: &mut Tx, back: bool) -> bool {
    main.step_tab(back);
    focus(main, tx);
    true
}

/// The tab that was closed last, of whichever server.
pub fn reopen(app: &mut App, tx: &mut Tx) -> bool {
    let done = app.reopen_tab();
    if done && let Some(main) = app.main() {
        focus(main, tx);
    }
    done
}

/// Escape on a new tab closes it.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let there = event.key == Key::Escape && tx.focused() == Some(NEW_TAB);
    there && app.main_mut().is_some_and(|main| close(main, tx))
}
