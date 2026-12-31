//! Settings, "Environments" (the web app's `/settings/connections`): this app's own, then every
//! saved server with what can be done to it, and "Add environment".

use rune::{Color, El, Tx, col, el, icon, row, text};
use talia_native_client::Machine;
use talia_native_client::connection::{State as Connection, WayOut};
use talia_native_client::failure::Failure;
use talia_native_client::machines_map::node_id;
use talia_native_client::offline::details::advice;
use talia_native_client::offline::{awaiting, headline};
use talia_native_parts::button::{Button, Size, Variant};

use crate::access_view::granted;
use crate::app::connect::is_of_account;
use crate::app::{App, Main, pins};
use crate::connection_details_view::{At, panel, toggle};
use crate::environments::{self, connection_of};
use crate::glance_view::machine_sign;
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::pin_view::pin;
use crate::preferences_view::around;
use crate::routes_view;
use crate::settings_page::{card, heading, switch};
use crate::updates_view::{self, InRow};
use crate::{machine_menu_view, machines_map_view};

/// `column`: how wide the page is.
pub(crate) fn page(look: &Look, app: &App, main: &Main, column: f32) -> El {
    let this_app = crate::access_extras_view::this_app(look, app);
    col()
        .key("environments-page")
        .gap(12.0)
        .children(this_app.map(|one| around(look, main, "local-environment", one)))
        .child(around(
            look,
            main,
            "remote-environments",
            saved(look, app, main, column),
        ))
        .child(crate::ssh_many_view::section(look, app))
        .children(crate::connect_view::of_environments(look, app))
}

/// "Environments": the map of the machines and their links, or their list.
fn saved(look: &Look, app: &App, main: &Main, column: f32) -> El {
    let room = column >= machines_map_view::ROOM && !app.machines.known.is_empty();
    let as_map = room && !app.machines.map.as_list;
    let add = button(look, "add-another", "Add environment", |app, _| {
        app.add_environment(None);
    });
    let head = row()
        .key("environments-head")
        .gap(8.0)
        .items_center()
        .child(heading(look, "Environments"))
        .child(el().grow(1.0))
        .children(room.then(|| ways_to_see(look, as_map)))
        .children(app.machines.unsaved().then(|| {
            button(look, "save-again-here", "Save again", |app, _| {
                app.save_again();
            })
        }))
        .child(add);
    let body = if as_map {
        machines_map_view::map(look, app, main, column)
    } else {
        list(look, app, main)
    };
    // Once for all machines, over the map as over the list.
    let here = app.network_said().map(|said| {
        let line = |words: String, ink| text(words).font(TINY).color(ink).wrap();
        col()
            .key("network-trouble")
            .role("status")
            .label(said.headline.as_str())
            .px(4.0)
            .gap(2.0)
            .child(line(said.headline, look.text))
            .children(said.advice.map(|advice| line(advice, look.muted)))
    });
    col().gap(8.0).child(head).children(here).child(body)
}

/// "Map" and "List": the one that is shown is marked.
fn ways_to_see(look: &Look, as_map: bool) -> El {
    let one = |key: &str, words: &str, shown: bool, as_list: bool| {
        el().key(key.to_owned())
            .role("radio")
            .label(words.to_owned())
            .focusable(true)
            .press_on_return()
            .checked(shown)
            .h(24.0)
            .px(10.0)
            .center()
            .radius(6.0)
            .fill(if shown {
                look.hover
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| app.machines.map.as_list = as_list)
            .child(text(words.to_owned()).font(TINY).color(if shown {
                look.text
            } else {
                look.muted
            }))
    };
    row()
        .key("environments-view")
        .role("radiogroup")
        .label("Show environments as")
        .focus_group()
        .padding(1.0)
        .gap(2.0)
        .radius(7.0)
        .border(1.0, look.line)
        .child(one("environments-as-map", "Map", as_map, false))
        .child(one("environments-as-list", "List", !as_map, true))
}

/// What the list has of one machine, for its details on the map. `id` is that of the node.
pub(crate) fn entry_of(look: &Look, app: &App, main: &Main, id: &str) -> Option<El> {
    let mut known = app.machines.known.iter();
    let machine = known.find(|one| node_id(&one.environment_id) == id)?;
    let pinned = main.machine_pinned(&machine.environment_id);
    Some(entry(look, app, main, machine, (pinned, true)))
}

/// The pinned servers first, and each part under its heading.
fn list(look: &Look, app: &App, main: &Main) -> El {
    let mut known: Vec<&Machine> = app.machines.known.iter().collect();
    known.sort_by_key(|one| !main.machine_pinned(&one.environment_id));
    let pinned: Vec<bool> = { known.iter() }
        .map(|one| main.machine_pinned(&one.environment_id))
        .collect();
    let any = pinned.contains(&true);
    let part = |key: &str, words: &str| {
        row()
            .key(key.to_owned())
            .px(4.0)
            .pt(4.0)
            .child(text(words.to_owned()).font(TINY).color(look.muted))
    };
    let mut list = col().key("saved-environments").role("list").gap(8.0);
    let mut rows = Vec::new();
    // Each part's card has a key, so that a heading that comes before it moves no button.
    let rows_of = |rows, pinned| {
        card(look, rows).key(if pinned {
            "saved-rows-pinned"
        } else {
            "saved-rows-other"
        })
    };
    for (at, machine) in known.into_iter().enumerate() {
        if pins::boundary(pinned.iter().copied(), at) {
            list = list.child(rows_of(std::mem::take(&mut rows), true));
            list = list.child(part("saved-other", "Other environments"));
        } else if any && at == 0 {
            list = list.child(part("saved-pinned", "Pinned"));
        }
        rows.push(entry(look, app, main, machine, (pinned[at], false)));
    }
    if !rows.is_empty() {
        list = list.child(rows_of(rows, pinned.last() == Some(&true)));
    }
    list
}

fn button(look: &Look, key: &str, words: &str, press: fn(&mut App, &mut Tx)) -> El {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(press)
        .key(key.to_owned())
        .press_on_return()
}

/// A button of one server's row: its name says which.
pub(crate) fn of_row(look: &Look, key: String, words: &str, named: String) -> El {
    el().key(key)
        .role("button")
        .label(named)
        .focusable(true)
        .press_on_return()
        .h(28.0)
        .px(10.0)
        .center()
        .radius(7.0)
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .child(text(words.to_owned()).font(SMALL_MEDIUM).color(look.text))
}

/// How a saved server is. `connecting`: it is being reached over SSH.
pub(crate) fn state_words(connection: Option<&Connection>, connecting: bool) -> &'static str {
    match connection {
        _ if connecting => "Connecting…",
        Some(Connection::Connected { .. }) => "Connected",
        Some(Connection::Connecting { .. }) => "Connecting…",
        Some(Connection::Waiting { reason, .. }) if reason.awaits_approval() => {
            "Waiting for approval"
        }
        Some(Connection::Waiting { .. } | Connection::Blocked { .. }) | None => "Not connected",
    }
}

/// What failed on the way to the machine and what to try first, with "Details" of it. `refused`: no
/// attempt follows by itself, and "Reconnect" stands beside it.
fn said_why(look: &Look, screen: &Main, id: &str, why: &Failure, refused: bool) -> El {
    let label = screen.environment.as_str();
    let open = screen.shows_details();
    let given_up = matches!(screen.standing(), Connection::Blocked { .. });
    // What to do about this computer's network stands over all machines.
    let of_here = screen.lacks_network();
    let (headline, ink) = if why.awaits_approval() {
        (awaiting(label), look.text)
    } else if of_here {
        (headline(label, why), look.muted)
    } else {
        (headline(label, why), look.failed)
    };
    col()
        .key(format!("machine-why:{id}"))
        .gap(2.0)
        .child(text(headline).font(TINY).color(ink).wrap())
        // The opened details begin with it.
        .children((!open && !of_here).then(|| {
            text(advice(label, why, given_up))
                .font(TINY)
                .color(look.muted)
                .wrap_anywhere()
        }))
        .child(toggle(look, screen, At::Row(id), None))
        .children(open.then(|| panel(look, screen, why, At::Row(id), !refused)))
}

/// "Permissions", which shows and hides them.
fn permissions_toggle(look: &Look, app: &App, id: &str, label: &str) -> El {
    let open = app.machines.row.lists_permissions(id);
    let of = id.to_owned();
    Button::new("Permissions")
        .variant(Variant::GhostMuted)
        .size(Size::Micro)
        .trailing(if open {
            &icons::CHEVRON_UP
        } else {
            &icons::CHEVRON_DOWN
        })
        .build(look.paint())
        .key(format!("machine-permissions:{id}"))
        .label(format!("Permissions at {label}"))
        .expanded(open)
        .on_press(move |app: &mut App| app.toggle_machine_permissions(&of))
        .press_on_return()
}

/// What this app may do at a machine. `screen`: it is connected.
fn permissions(look: &Look, id: &str, screen: Option<&Main>) -> El {
    let line = |words: &str| text(words.to_owned()).font(TINY).color(look.muted).wrap();
    let block = col()
        .key(format!("machine-permissions-list:{id}"))
        .max_w(448.0)
        .gap(6.0)
        .pt(8.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], look.line);
    let Some(screen) = screen else {
        let words = "Connect to this environment to view this session\u{2019}s permissions.";
        return block.child(line(words));
    };
    match screen.session_scopes() {
        Some(scopes) => block
            .child(line(
                "These permissions apply to your active route. Other routes may have different \
                 permissions.",
            ))
            .children(granted(look, scopes)),
        None => {
            let why = screen.session_unverified();
            block.child(line(why.unwrap_or("Checking permissions…")))
        }
    }
}

/// `details`: it is alone on the map, with all that there is to it.
fn entry(
    look: &Look,
    app: &App,
    main: &Main,
    machine: &Machine,
    (pinned, details): (bool, bool),
) -> El {
    let id = machine.environment_id.as_str();
    // A screen hears of a new name before the list is read again.
    let screen = app.screen_of(id);
    let label = screen.map_or(machine.label.as_str(), |one| one.environment.as_str());
    let connection = connection_of(app, main, id);
    // It may be connected over the account while the connection by SSH is made.
    let connected = matches!(connection, Some(Connection::Connected { .. }));
    let connecting = !connected && app.ssh.connecting(id);
    // Also while it is asked once more, every few seconds.
    let awaits = !connecting && screen.is_some_and(Main::awaits_approval);
    let is_off = app.is_switched_off(id);
    let restarts = !connecting && screen.is_some_and(Main::restarts_to_update);
    let state = if is_off {
        "Off"
    } else if restarts {
        "Restarting"
    } else if awaits {
        "Waiting for approval"
    } else {
        state_words(connection, connecting)
    };
    // Why the last attempt failed stays while the next one is under way.
    let why = { screen.filter(|_| !connecting && !restarts) }
        .and_then(|screen| Some((screen, screen.why_unconnected()?)));
    // Said above already: what is missing is a button, unless "Reconnect" is there.
    let waits_for_ssh = screen.is_some_and(Main::waits_for_ssh);
    // Where nothing but a new pairing helps, or may.
    let pair = !connecting
        && !awaits
        && !is_off
        && !restarts
        && !is_of_account(machine)
        && !waits_for_ssh
        && matches!(
            connection,
            None | Some(
                Connection::Waiting { .. }
                    | Connection::Blocked {
                        way_out: WayOut::Pair,
                        ..
                    }
            )
        );
    let (renamed, asked, connects) = (id.to_owned(), id.to_owned(), id.to_owned());
    // One that turned the app away, say for its version, is not tried again by itself.
    let refused = !connecting
        && matches!(
            connection,
            Some(Connection::Blocked { way_out, .. }) if *way_out != WayOut::Pair
        );
    let retried = id.to_owned();
    let sign_in = matches!(
        connection,
        Some(Connection::Blocked {
            way_out: WayOut::SignIn,
            ..
        })
    );
    // One that was not opened, as the Keychain refused its token: it is asked for once more. Any
    // other needs no switch: a press on a thread of it is all that it takes, and a page of the
    // settings about one machine has the picker of it.
    let there = (!app.has_screen(id) && !is_off).then(|| id.to_owned());
    let ssh = { app.ssh.trouble(id) }
        .filter(|_| !(waits_for_ssh && refused))
        .map(|words| {
            let then = match app.ssh.tries_again(id) {
                Some(true) => Some("It is tried again by itself."),
                Some(false) => Some("It is not tried again by itself."),
                None => None,
            };
            let words = (!waits_for_ssh || why.is_none()).then(|| words.to_owned());
            (words, then)
        })
        .or_else(|| {
            let is_away = !matches!(connection, Some(Connection::Connected { .. }));
            let (words, again) =
                { app.ssh.server_gone(id) }.filter(|_| is_away && !(waits_for_ssh && refused))?;
            let then = if again {
                "It is tried again by itself."
            } else {
                "It is not started by itself."
            };
            let words = (!waits_for_ssh || why.is_none()).then(|| words.to_owned());
            Some((words, Some(then)))
        });
    let shut = app.own_way_words(machine, why.map(|(_, why)| why.words.as_str()));
    let begins = id.to_owned();
    // The app looks after the server of this computer itself, as upstream after its own.
    let has_routes = !app.is_this_computer(id);
    let routes = (has_routes && (details || app.lists_ways(id)))
        .then(|| routes_view::list(look, app, machine, label));
    let asks = (app.machines.removing.as_deref() == Some(id))
        .then(|| environments::confirm(app, look, machine))
        .or_else(|| environments::confirm_off(app, look, machine));
    let dim = if is_off { 0.7 } else { 1.0 };
    let sign = screen.map_or(&icons::SERVER, |one| {
        machine_sign(one.drawn_config().machine())
    });
    let offer = app.server_offer_of(id);
    let apart = app.apart_of(id);
    let update = screen.map_or_else(InRow::default, |screen| {
        updates_view::in_row(look, id, screen, (offer.as_ref(), apart.as_ref()))
    });
    // Its version says something where it is behind.
    let mut about = format!("{state} · {}", app.way_words(machine));
    if let Some(offer) = &offer {
        about = format!("{about} · {}", offer.from);
    }
    let about = text(about)
        .key(format!("machine-state:{id}"))
        .font(TINY)
        .color(look.muted)
        .wrap_anywhere();
    let about = match &offer {
        Some(offer) => about.help(format!("Update available: {} → {}", offer.from, offer.to)),
        None => about,
    };
    let toggle = app.has_switch(id).then(|| {
        let (switched, does) = (
            id.to_owned(),
            if is_off { "Switch on" } else { "Switch off" },
        );
        switch(look, !is_off)
            .key(format!("machine-switch:{id}"))
            .label(format!("{does} {label}"))
            .help(does)
            .on_press(move |app: &mut App, tx: &mut Tx| app.press_switch(&switched, tx))
    });
    let name = col()
        .grow(1.0)
        .min_w(160.0)
        .gap(3.0)
        .child(
            text(label)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate()
                .opacity(dim),
        )
        .child(about)
        .child(
            row()
                .gap(4.0)
                .children((has_routes && !details).then(|| routes_view::toggle(look, app, machine)))
                .child(permissions_toggle(look, app, id, label))
                .child(el().grow(1.0)),
        );
    let pair_again = || {
        let id = id.to_owned();
        of_row(
            look,
            format!("machine-pair:{id}"),
            "Pair again",
            format!("Pair {label} again"),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| app.pair_machine_again(&id, tx))
    };
    let actions = row()
        .gap(6.0)
        .max_w_full()
        .flex_wrap()
        .items_center()
        .child(
            pin(look, format!("machine-pin:{id}"), id, label, pinned)
                .focusable(true)
                .checked(pinned),
        )
        .children(toggle)
        .children(update.press)
        .children(there.map(|there| {
            of_row(
                look,
                format!("machine-show:{there}"),
                "Open",
                format!("Open {label}"),
            )
            .on_press(move |app: &mut App, tx: &mut Tx| app.go_to_machine(&there, tx))
        }))
        .children(sign_in.then(|| {
            of_row(
                look,
                format!("machine-sign-in:{id}"),
                "Sign in",
                format!("Sign in to Talia Connect to connect to {label}"),
            )
            .on_press(|app: &mut App| app.sign_in_to_connect(|_, _, _| ()))
        }))
        .children(refused.then(|| {
            of_row(
                look,
                format!("machine-reconnect:{id}"),
                "Reconnect",
                format!("Reconnect {label}"),
            )
            .on_press(move |app: &mut App| app.reconnect_machine(&retried))
        }))
        .children(pair.then(pair_again))
        .child(
            of_row(
                look,
                format!("machine-rename:{id}"),
                "Rename…",
                format!("Rename {label}…"),
            )
            .on_press(move |app: &mut App| app.ask_to_rename(&renamed)),
        )
        .child(
            of_row(
                look,
                format!("machine-remove:{id}"),
                "Remove…",
                format!("Remove {label}…"),
            )
            .on_press(move |app: &mut App| app.ask_to_remove(Some(&asked))),
        )
        .child(machine_menu_view::trigger(look, app, machine, label));
    let permissions = { app.machines.row.lists_permissions(id) }
        .then(|| permissions(look, id, screen.filter(|_| connected)));
    col()
        .key(format!("machine:{id}"))
        .role("listitem")
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .child(
            row()
                .gap(12.0)
                .items_center()
                .flex_wrap()
                .child(icon(sign, 16.0).color(look.muted).opacity(dim))
                .child(name)
                .child(actions),
        )
        .children(update.below)
        .children(routes)
        .children(permissions)
        .children(app.without_connect(id).map(|words| {
            text(words)
                .key(format!("machine-without-connect:{id}"))
                .font(TINY)
                .color(look.muted)
                .wrap()
        }))
        .children(why.map(|(screen, why)| said_why(look, screen, id, why, refused)))
        .children(shut.map(|own| {
            let try_again = || {
                of_row(
                    look,
                    format!("machine-own-again:{id}"),
                    "Try again",
                    format!("Try the own route of {label} again"),
                )
                .on_press(move |app: &mut App| app.begin_own_ways(&begins))
            };
            // Once in a row is enough.
            let helps = if own.pair {
                (!pair).then(pair_again)
            } else {
                Some(try_again())
            };
            col()
                .key(format!("machine-own:{id}"))
                .gap(4.0)
                .items_start()
                .child(text(own.words).font(TINY).color(look.muted).wrap())
                .children(helps)
        }))
        .children(ssh.map(|(words, then)| {
            col()
                .key(format!("machine-ssh:{id}"))
                .gap(4.0)
                .items_start()
                .children(words.map(|words| text(words).font(TINY).color(look.failed).wrap()))
                .children(then.map(|then| text(then).font(TINY).color(look.muted).wrap()))
                .child(
                    of_row(
                        look,
                        format!("machine-connect:{id}"),
                        "Connect",
                        format!("Connect to {label}"),
                    )
                    .on_press(move |app: &mut App| app.ssh_connect_asked(&connects)),
                )
        }))
        .children(asks)
}
