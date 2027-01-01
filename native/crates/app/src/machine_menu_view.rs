//! The "…" of a machine's row in the settings: its name, its sign, its MCP URL, and "Remove", as in
//! the web app.

use rune::{El, Tx};
use rune_kit::{Menu, MenuEntry, MenuItem};
use talia_native_client::Machine as Known;
use talia_native_client::connection::State as Connection;
use talia_native_client::settings::Machine;
use talia_native_parts::button::{IconButton, Square, Variant};

use crate::access_extras_view::{NO_RIGHT, label};
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::glance_view::machine_sign;
use crate::icons;
use crate::look::Look;

fn key(id: &str) -> String {
    format!("machine-menu:{id}")
}

/// The button at the end of the row.
pub(crate) fn trigger(look: &Look, app: &App, machine: &Known, name: &str) -> El {
    let id = machine.environment_id.as_str();
    let open = app.machines.row.menu() == Some(id);
    let said = format!("More actions for {name}");
    let button = IconButton::new(&icons::DOTS, said)
        .variant(Variant::GhostMuted)
        .size(Square::Xs)
        .icon_size(13.0)
        .build(look.paint())
        .key(format!("machine-more:{id}"))
        .expanded(open);
    let of = id.to_owned();
    Menu::new(key(id))
        .trigger(button)
        .open(open)
        .on_toggle(move |app: &mut App| app.toggle_machine_menu(&of))
        .build_trigger(&look.kit)
}

/// Why its sign cannot be changed.
fn locked(screen: Option<&Main>) -> Option<&str> {
    let connected = screen
        .filter(|main| matches!(main.view.connection, Connection::Connected { .. }))
        .filter(|main| main.server_config().loaded());
    let Some(main) = connected else {
        return Some("Connect to this environment to change its icon.");
    };
    match main.may("settings:write") {
        Some(true) => None,
        Some(false) => Some(NO_RIGHT),
        None => Some((main.session_unverified()).unwrap_or("Checking permissions…")),
    }
}

/// The open menu, over everything else.
pub(crate) fn layers(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    // The button it belongs to stands on that page alone.
    let shown = main.settings_page() == Some(Page::Environments);
    let Some(id) = app.machines.row.menu().filter(|_| shown) else {
        return;
    };
    let mut known = app.machines.known.iter();
    let Some(machine) = known.find(|one| one.environment_id == id) else {
        return;
    };
    let screen = app.screen_of(id);
    let name = screen.map_or(machine.label.as_str(), |one| one.environment.as_str());
    let shown = screen.map_or_else(Machine::default, |one| one.drawn_config().machine());
    let detected = screen.and_then(Main::detected_machine);
    let why = locked(screen);
    let mut signs = Vec::new();
    if let Some(why) = why {
        let item = MenuItem::new(why).key("machine-sign-locked");
        signs.push(MenuEntry::item(item.aria_disabled(true).wrap(true)));
        signs.push(MenuEntry::Separator);
    }
    for kind in Machine::ALL {
        let mut item = MenuItem::new(label(kind))
            .key(format!("machine-sign:{}", kind.wire()))
            .icon(machine_sign(kind))
            .radio(kind == shown)
            .aria_disabled(why.is_some());
        if kind == detected.unwrap_or_default() {
            item = item.badge(if detected.is_some() {
                "detected"
            } else {
                "default"
            });
        }
        if why.is_none() {
            let of = id.to_owned();
            item = item.on_select(move |app: &mut App| app.choose_sign_of(&of, kind.wire()));
        }
        signs.push(MenuEntry::item(item));
    }
    let (renamed, removed) = (id.to_owned(), id.to_owned());
    let mut menu = Menu::new(key(id))
        .label(format!("Actions for {name}"))
        .open(true)
        .on_close(App::close_machine_menu)
        .item(
            MenuItem::new("Rename…")
                .key(format!("machine-rename:{id}"))
                .icon(&icons::PENCIL)
                .on_select(move |app: &mut App| {
                    app.close_machine_menu();
                    app.ask_to_rename(&renamed);
                }),
        )
        .item(
            MenuItem::new("Icon")
                .key("machine-signs")
                .icon(machine_sign(shown))
                .submenu(signs, app.machines.row.shows_signs())
                .on_submenu(App::show_machine_signs),
        );
    if app.machine_mcp_url(id).is_some() {
        let of = id.to_owned();
        menu = menu.item(
            MenuItem::new("Copy MCP URL")
                .key("machine-copy-mcp")
                .icon(&icons::COPY)
                .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                    app.copy_machine_mcp_url(&of, tx);
                }),
        );
    }
    menu = menu.separator().item(
        MenuItem::new("Remove from this device…")
            .key(format!("machine-remove:{id}"))
            .icon(&icons::TRASH)
            .danger(true)
            .on_select(move |app: &mut App| {
                app.close_machine_menu();
                app.ask_to_remove(Some(&removed));
            }),
    );
    menu.build_overlay(&app.look(dark).kit, layer);
}
