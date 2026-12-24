//! The paired servers, at the foot of the sidebar: which one is shown, the list to switch with,
//! "Add environment" and removing one.

use rune::{El, Key, KeyEvent, Mods, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::Machine;
use talia_native_client::connection::State as Connection;

use crate::app::{App, Main, pins};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::opened::opened;
use crate::pin_view::pin;
use crate::{icons, keys, sidebar};

/// On the rail: which server this is, and whether it is reached. A press shows the list.
pub fn sign(main: &Main, look: &Look) -> El {
    let lost = matches!(
        main.view.connection,
        Connection::Waiting { .. } | Connection::Blocked { .. }
    );
    let words = if lost {
        format!("{} · Not connected", main.environment)
    } else {
        main.environment.clone()
    };
    el().key("rail-environment")
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .role("button")
        .focusable(true)
        .label(words.as_str())
        .help(words.as_str())
        .hover_fill(look.hover)
        .child(icon(&icons::SERVER, 16.0).color(if lost { look.failed } else { look.muted }))
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.sidebar_hidden = false;
                main.move_panels(tx);
            }
            if !app.machines.open {
                app.toggle_machines();
            }
        })
}

pub fn switcher(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let open = app.machines.open;
    let head = row()
        .key("environments")
        .role("button")
        .label("Environments")
        .focusable(true)
        .h(32.0)
        .px(8.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App| app.toggle_machines())
        .child(icon(&icons::SERVER, 16.0).color(look.muted))
        .child(
            text(main.environment.as_str())
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .truncate(),
        )
        .child(
            icon(
                if open {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON_UP
                },
                14.0,
            )
            .color(look.muted),
        );
    let list = open.then(|| {
        col()
            .key("environment-list")
            .role("list")
            .gap(2.0)
            .children(entries(app, main, look))
            .children(app.machines.unsaved().then(|| {
                sidebar::button(look, "save-again", "Save again", |app, _: &mut Tx| {
                    app.save_again();
                })
            }))
            .child(sidebar::button(
                look,
                "add-environment",
                "Add environment",
                |app, _: &mut Tx| app.add_machine(),
            ))
    });
    col()
        .px(8.0)
        .pt(4.0)
        .gap(4.0)
        .child(el().h(1.0).fill(look.line))
        .child(head)
        .children(list)
        // Not wherever the keyboard is: the list can stay open while a turn runs, and Escape in
        // the message is for that turn.
        .on_key(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let closes =
                app.machines.open && event.key == Key::Escape && event.mods == Mods::default();
            if closes {
                app.toggle_machines();
                tx.focus("environments", tx.focus_visible());
            }
            closes
        })
}

/// The saved servers, the pinned ones first and each part under its heading (`ConnectionsSettings`).
fn entries(app: &App, main: &Main, look: &Look) -> Vec<El> {
    let mut known: Vec<&Machine> = app.machines.known.iter().collect();
    known.sort_by_key(|one| !main.machine_pinned(&one.environment_id));
    let pinned: Vec<bool> = { known.iter() }
        .map(|one| main.machine_pinned(&one.environment_id))
        .collect();
    let any = pinned.contains(&true);
    let heading = |key: &str, words: &str| {
        row()
            .key(key.to_owned())
            .px(8.0)
            .pt(2.0)
            .child(text(words.to_owned()).font(TINY).color(look.muted))
    };
    let mut entries = Vec::new();
    for (at, machine) in known.into_iter().enumerate() {
        if any && at == 0 {
            entries.push(heading("environments-pinned", "Pinned"));
        }
        if pins::boundary(pinned.iter().copied(), at) {
            entries.push(heading("environments-other", "Other environments"));
        }
        entries.push(entry(app, main, look, machine, pinned[at]));
    }
    entries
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

/// What the list says under a server's name: its address, and that it is not reached when that is
/// known.
fn said(app: &App, main: &Main, machine: &Machine) -> String {
    let id = machine.environment_id.as_str();
    let origin = address_of(app, machine);
    if app.ssh.connecting(id) {
        return format!("Connecting… · {origin}");
    }
    match connection_of(app, main, id) {
        Some(Connection::Waiting { .. } | Connection::Blocked { .. }) => {
            format!("Not connected · {origin}")
        }
        _ => origin,
    }
}

fn entry(app: &App, main: &Main, look: &Look, machine: &Machine, pinned: bool) -> El {
    let id = machine.environment_id.as_str();
    // A screen hears of a new name before the list is read again.
    let screen = app.screen_of(id);
    let label = screen.map_or(machine.label.as_str(), |one| one.environment.as_str());
    let shown = app.machines.current.as_deref() == Some(id);
    let (switch, ask) = (id.to_owned(), id.to_owned());
    let choice = row()
        .key(format!("environment:{id}"))
        .role("button")
        .label(label)
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .px(8.0)
        .py(4.0)
        .gap(8.0)
        .radius(8.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App, tx: &mut Tx| app.switch_machine(&switch, tx))
        .child(
            el().size(14.0, 14.0)
                .children(shown.then(|| icon(&icons::CHECK, 14.0).color(look.text))),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(text(label).font(SMALL_MEDIUM).color(look.text).truncate())
                .child(
                    text(said(app, main, machine))
                        .font(TINY)
                        .color(look.muted)
                        .truncate(),
                ),
        );
    let renamed = id.to_owned();
    let rename = el()
        .key(format!("rename-environment:{id}"))
        .role("button")
        .label(format!("Rename {label}…"))
        .help("Rename…")
        .focusable(true)
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| app.ask_to_rename(&renamed))
        .child(icon(&icons::PEN_LINE, 14.0).color(look.muted));
    let remove = el()
        .key(format!("remove-environment:{id}"))
        .role("button")
        .label(format!("Remove {label}"))
        .help("Remove")
        .focusable(true)
        .size(28.0, 28.0)
        .radius(8.0)
        .center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| app.ask_to_remove(Some(&ask)))
        .child(icon(&icons::CLOSE, 14.0).color(look.muted));
    let asked = (app.machines.removing.as_deref() == Some(id)).then(|| confirm(app, look, machine));
    let connect = app.ssh.trouble(id).map(|why| {
        let again = id.to_owned();
        col()
            .key(format!("ssh-again:{id}"))
            .px(30.0)
            .gap(4.0)
            .child(text(why.to_owned()).font(TINY).color(look.failed).wrap())
            .child(
                Button::new("Connect")
                    .variant(ButtonVariant::Ghost)
                    .control_size(ControlSize::Small)
                    .on_press(move |app: &mut App| app.ssh_connect_asked(&again))
                    .build(&look.kit)
                    .key(format!("ssh-connect:{id}")),
            )
    });
    col()
        .key(format!("environment-item:{id}"))
        .role("listitem")
        .child(
            row()
                .items_center()
                .gap(2.0)
                .child(choice)
                .child(
                    pin(look, format!("environment-pin:{id}"), id, label, pinned)
                        // A menu keeps its pins out of Tab; this list does not.
                        .focusable(true)
                        .checked(pinned),
                )
                .child(rename)
                .child(remove),
        )
        .children(connect)
        .children(asked)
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
                        .on_press(keys::meant(move |app, tx| app.remove_machine(&id, tx)))
                        .child(text("Remove").font(SMALL_MEDIUM).color(look.failed)),
                ),
        )
}

/// The list open over a thread, with invented servers.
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
    app.machines.open = true;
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
