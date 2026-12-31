//! The paired servers: how each is reached, the line in the sidebar that one is not, and the
//! question before one is removed. What is done to them is in the settings (`environments_page`).

use rune::{El, Tx, col, el, icon, row, text};
use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;

use crate::app::connect::is_of_account;
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::opened::opened;
use crate::{icons, keys, sidebar};

/// Over the foot of the sidebar while a server that is not on the window cannot be reached: which,
/// and the way to the page where something can be done about it. One on the window has its banner, and
/// on that page itself all is said already.
pub(crate) fn lost(app: &App, look: &Look) -> Option<El> {
    if app.main().and_then(Main::settings_page) == Some(Page::Environments) {
        return None;
    }
    let away = || app.machines.every_parked_by_id().map(|(_, main)| main);
    let named = |main: &Main| main.aside && (main.is_lost() || main.lacks_network());
    let names = |only: fn(&Main) -> bool| -> Option<String> {
        let names: Vec<&str> = { away() }
            .filter(|main| named(main) && only(main))
            .map(|main| main.environment.as_str())
            .collect();
        (!names.is_empty()).then(|| format!("Not connected: {}", names.join(", ")))
    };
    let whole = names(|_| true)?;
    // What is wrong here is said once, and not of each machine.
    let here = { app.network_said() }.filter(|_| names(Main::lacks_network).is_some());
    let (words, whole) = match here {
        Some(said) => {
            let others = names(|main| !main.lacks_network());
            let whole = format!("{}. {whole}", said.headline);
            let words = match others {
                Some(others) => format!("{}. {others}", said.brief),
                None => said.brief,
            };
            (words, whole)
        }
        None => (whole.clone(), whole),
    };
    let line = row()
        .key("environments-lost")
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(whole.as_str())
        .help(whole.as_str())
        .h(32.0)
        .px(8.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(icon(&icons::SERVER, 16.0).color(look.failed))
        .child(
            text(words)
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_settings(Page::Environments);
            }
        });
    Some(col().key("environments-lost-line").px(8.0).child(line))
}

/// How the connection to a saved server stands, where it has a screen. `main` is the shown one.
pub(crate) fn connection_of<'a>(app: &'a App, main: &'a Main, id: &str) -> Option<&'a Connection> {
    if app.machines.current.as_deref() == Some(id) {
        return Some(main.standing());
    }
    app.machines.parked(id).map(|kept| kept.standing())
}

/// Where a server is reached: the name SSH has for it, or its address.
pub(crate) fn address_of(app: &App, machine: &Machine) -> String {
    let over = app.ssh.name(&machine.environment_id);
    over.unwrap_or_else(|| crate::ssh_view::address(&machine.origin).to_owned())
}

/// Asked before a server is switched off with something on its screen that is kept nowhere else.
pub(crate) fn confirm_off(app: &App, look: &Look, machine: &Machine) -> Option<El> {
    let asked = { app.machines.switching_off.as_ref() }
        .filter(|asked| asked.environment_id == machine.environment_id)?;
    let (title, loses) = (
        format!("Switch off {}?", machine.label),
        format!("Not saved or sent, and lost: {}", asked.loses),
    );
    let question = col()
        .key("switch-off-question")
        .role("alertdialog")
        .label("Switch off environment")
        .on_escape(|app: &mut App, tx: &mut Tx| app.answer_switch_off(false, tx))
        .mt(2.0)
        .padding(10.0)
        .gap(6.0)
        .radius(8.0)
        .fill(look.raised)
        .child(text(title).font(SMALL_MEDIUM).color(look.text).wrap())
        .child(text(loses).font(TINY).color(look.failed).wrap())
        .child(
            row()
                .gap(6.0)
                .child(opened(
                    sidebar::button(look, "switch-off-cancel", "Cancel", |app, tx| {
                        app.answer_switch_off(false, tx);
                    }),
                    "switch-off-cancel",
                ))
                .child(sidebar::button(
                    look,
                    "switch-off-confirm",
                    "Switch off",
                    keys::meant(|app, tx| app.answer_switch_off(true, tx)),
                )),
        );
    let stops = vec!["switch-off-cancel", "switch-off-confirm"];
    Some(keys::holds_tab(question, "switch-off-question", stops))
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
    let account = crate::connect_view::stays_in_account(look, app, machine);
    let leads = "remove-connect-settings";
    let has_leads = { account.iter() }
        .flat_map(|part| part.children.iter())
        .any(|one| one.key.as_deref() == Some(leads));
    let mut stops = vec!["remove-cancel", "remove-confirm"];
    if has_leads {
        stops.insert(0, leads);
    }
    let question = col()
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
            text(format!(
                "{}{}",
                if is_of_account(machine) {
                    "This forgets its pairing, credentials, and cached threads here."
                } else {
                    "This forgets its pairing and credentials here."
                },
                if app.has_switch(&id) && !app.is_switched_off(&id) {
                    " Switch it off instead to keep it saved."
                } else {
                    ""
                }
            ))
            .font(TINY)
            .color(look.muted)
            .wrap(),
        )
        .children(account)
        // Two servers may have one name. One of the account has said above how it is reached.
        .children((!is_of_account(machine)).then(|| {
            text(crate::ssh_view::address(&machine.origin).to_owned())
                .font(TINY)
                .color(look.muted)
                .wrap_anywhere()
        }))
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
        );
    keys::holds_tab(question, "remove-question", stops)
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
