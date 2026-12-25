//! The paired servers: how each is reached, the sign at the foot of the sidebar that one is not, and
//! the question before one is removed. What is done to them is in the settings (`environments_page`).

use rune::{El, Tx, col, el, icon, row, text};
use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;

use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::opened::opened;
use crate::release_view::foot_button;
use crate::{icons, keys, sidebar};

/// The key of the sign that a server is not reached.
const LOST: &str = "environments-lost";

/// At the foot of the sidebar while a server that is not shown cannot be reached: which, and the way
/// to the page where something can be done about it. The shown one has its banner.
pub(crate) fn lost(app: &App, look: &Look) -> Option<El> {
    let names: Vec<&str> = { app.machines.every_parked_by_id() }
        .filter(|(_, main)| away(&main.view.connection))
        .map(|(_, main)| main.environment.as_str())
        .collect();
    if names.is_empty() {
        return None;
    }
    let words = format!("Not connected: {}", names.join(", "));
    Some(
        foot_button(look, LOST)
            .label(words.as_str())
            .help(words.as_str())
            .press_on_return()
            .child(icon(&icons::SERVER, 16.0).color(look.failed))
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_settings(Page::Environments);
                }
            }),
    )
}

/// Not reached, and more than a moment's break: the second attempt failed too, or none helps.
fn away(connection: &Connection) -> bool {
    match connection {
        Connection::Connecting { failures } | Connection::Waiting { failures, .. } => *failures > 1,
        Connection::Blocked { .. } => true,
        Connection::Connected { .. } => false,
    }
}

/// How the connection to a saved server stands, where it has a screen. `main` is the shown one.
pub(crate) fn connection_of<'a>(app: &'a App, main: &'a Main, id: &str) -> Option<&'a Connection> {
    if app.machines.current.as_deref() == Some(id) {
        return Some(&main.view.connection);
    }
    app.machines.parked(id).map(|kept| &kept.view.connection)
}

/// Where a server is reached: the name SSH has for it, or its address.
pub(crate) fn address_of(app: &App, machine: &Machine) -> String {
    let over = app.ssh.name(&machine.environment_id);
    over.unwrap_or_else(|| crate::ssh_view::address(&machine.origin).to_owned())
}

/// Asked before a server and its token are forgotten, in the web app's words.
pub(crate) fn confirm(app: &App, look: &Look, machine: &Machine) -> El {
    let id = machine.environment_id.clone();
    let unsaved = app.unsaved_files_of(&id);
    let lost = (!unsaved.is_empty()).then(|| {
        text(format!("Not saved yet, and lost: {}", unsaved.join(", ")))
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    col()
        .key("remove-question")
        .role("alertdialog")
        .label("Remove environment")
        .on_escape(|app: &mut App, _: &mut Tx| app.ask_to_remove(None))
        .mt(2.0)
        .padding(10.0)
        .gap(6.0)
        .radius(8.0)
        .fill(look.raised)
        .child(
            text(format!("Remove {} from this device?", machine.label))
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .child(
            text("This forgets its pairing and credentials here.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
        // Two servers may have one name.
        .child(
            text(machine.origin.clone())
                .font(TINY)
                .color(look.muted)
                .wrap_anywhere(),
        )
        .children(lost)
        .children(
            app.machines
                .removing_loses
                .clone()
                .map(|words| text(words).font(TINY).color(look.failed).wrap()),
        )
        .child(
            row()
                .gap(6.0)
                // It has the keyboard, so that a second press of the key that asked says no.
                .child(opened(
                    sidebar::button(look, "remove-cancel", "Cancel", |app, _| {
                        app.ask_to_remove(None);
                    })
                    .role("button")
                    .label("Cancel")
                    .focusable(true)
                    .press_on_return(),
                    "remove-cancel",
                ))
                .child(
                    el().key("remove-confirm")
                        .role("button")
                        .label("Remove")
                        .focusable(true)
                        .press_on_return()
                        .h(28.0)
                        .px(10.0)
                        .center()
                        .radius(7.0)
                        .border(1.0, look.failed)
                        .hover_fill(look.hover)
                        // A question that closes above moves this one under the pointer.
                        .on_press(keys::meant(move |app, tx| app.answer_removal(&id, tx)))
                        .child(text("Remove").font(SMALL_MEDIUM).color(look.failed)),
                ),
        )
}

/// A thread, with two invented servers.
pub(crate) fn scene(app: &mut App, dark: bool) {
    crate::scenes::tools(app, dark);
    let known = |id: &str, label: &str, origin: &str| Machine {
        environment_id: id.to_owned(),
        label: label.to_owned(),
        origin: origin.to_owned(),
        current: id == "workshop",
    };
    app.machines.known = vec![
        known(
            "workshop",
            "Workshop",
            "https://workshop.example.ts.net:8443",
        ),
        known("laptop", "Laptop", "http://127.0.0.1:4773"),
    ];
    app.machines.current = Some("workshop".to_owned());
    if let Some(main) = app.main_mut() {
        main.environment = "Workshop".to_owned();
    }
}

/// "Rename environment" open over a thread, for a server that takes a name.
pub(crate) fn renaming(app: &mut App, dark: bool) {
    scene(app, dark);
    if let Some(main) = app.main_mut() {
        let mut config = main.server_config().value().clone();
        config["environment"]["label"] = "Workshop".into();
        config["environment"]["capabilities"]["environmentName"] = true.into();
        main.set_config(&config);
    }
    app.ask_to_rename("workshop");
}
