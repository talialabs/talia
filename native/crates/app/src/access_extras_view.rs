//! The machine's rows of Sharing & access, of the web app's "This machine" section: its icon, the
//! preview tunnel, whether it is in the person's Talia Connect account, whether webhooks are held for
//! it while it is away, and whether new devices of the account wait for approval. Upstream's "Publish
//! agent activity" is for its phone app and is not drawn.

use rune::{El, col, el, row, text};
use rune_kit::SelectOption;
use talia_native_client::connect::{Command, Control};
use talia_native_client::preferences::{AT_HOME, TALIA_CONNECT};
use talia_native_client::settings::Machine;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::about_view::link_button;
use crate::app::settings::{Choice, Page};
use crate::app::{App, Main};
use crate::connect_view::meter;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::preferences_view::around;
use crate::rows::copy_button;
use crate::settings_page::{Pick, card, heading, pick, setting, setting_noted, switch};
use crate::updates_view::server_version;

const ABOUT_TUNNEL: &str = "Lets other devices open this machine's local servers: browser tabs \
    loaded on the device, Open on this device, and port forwarding. Off: browser tabs stream from \
    this machine.";

pub(crate) fn label(kind: Machine) -> &'static str {
    match kind {
        Machine::Server => "Server",
        Machine::Cloud => "Cloud VM",
        Machine::Linux => "Linux/WSL",
        Machine::Desktop => "Desktop",
        Machine::Laptop => "Laptop",
        Machine::MacMini => "Mini PC",
        Machine::MacStudio => "Workstation",
    }
}

pub(crate) const NO_RIGHT: &str = "Your session on this environment cannot change its settings.";

fn icon_row(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let shown = main.server_config().machine();
    let detected = main.detected_machine();
    let marked = |kind: Machine| match detected {
        Some(found) if found == kind => format!("{} (detected)", label(kind)),
        None if kind == Machine::default() => format!("{} (default)", label(kind)),
        _ => label(kind).to_owned(),
    };
    // Until the server has said what this session may do, nothing is claimed about it.
    let may = main.may("settings:write");
    let words = match may {
        Some(false) => NO_RIGHT,
        _ => (main.session_unverified()).unwrap_or("The sign other apps show for this machine."),
    };
    let control = match may != Some(true) {
        true => vec![text(marked(shown)).font(SMALL).color(look.muted)],
        false => vec![pick(
            look,
            main,
            layer,
            Pick {
                choice: Choice::MachineIcon,
                key: "machine-icon",
                name: "Icon of this machine",
                options: (Machine::ALL.into_iter())
                    .map(|kind| SelectOption::new(kind.wire(), marked(kind)))
                    .collect(),
                current: Some(shown.wire().to_owned()),
                words: None,
                sign: None,
            },
            Main::choose_machine_icon,
        )],
    };
    setting(look, "Icon", words, None, control).key("machine-icon-row")
}

fn tunnel_row(look: &Look, main: &Main) -> El {
    let open = main.tunnel_open();
    let may = main.may(talia_native_client::access::WRITE);
    let pending = main.tunnel_pending();
    let words = match (pending, main.tunnel_unsure()) {
        (Some(true), _) => "Opening. Other devices may already reach local servers.",
        (Some(false), _) => "Closing. Until the server answers, the tunnel may still be open.",
        (None, _) if main.tunnel_stale() => {
            "No connection to the server: what it has now is not known, the tunnel may be open."
        }
        (None, true) => {
            "The last change was not confirmed: the tunnel may be open. Turn it off to close it."
        }
        (None, false) => ABOUT_TUNNEL,
    };
    let mut control = switch(look, open)
        .key("preview-tunnel")
        .label("Allow the preview tunnel");
    if may == Some(true) && pending.is_none() {
        control = control
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    // What may be open is closed by the next press, never opened again.
                    main.set_tunnel(!open);
                }
            })
            .press_on_return();
    } else {
        control = control.disabled(true);
    }
    // The switch keeps its place, and the focus, when the answer about this session arrives.
    let why = match may {
        Some(false) => Some("Your session on this environment cannot change its access."),
        _ => main.session_unverified(),
    };
    let note = why.map(|why| text(why).font(TINY).color(look.muted).wrap());
    setting_noted(look, "Preview tunnel", words, note, None, vec![control])
        .key("preview-tunnel-row")
}

/// What to run in a terminal, to be copied, and what to do when talia is not there.
pub(crate) fn command_block(look: &Look, key: &str, command: &Command) -> El {
    let line = row()
        .items_center()
        .gap(8.0)
        .pl(10.0)
        .pr(4.0)
        .py(4.0)
        .radius(values::CONTROL)
        .fill(look.code)
        .border(1.0, look.line)
        .child(
            text(command.line.clone())
                .key(key.to_owned())
                .font(TINY.mono())
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .wrap_anywhere(),
        )
        .child(copy_button(
            look.muted,
            look.hover,
            &format!("{key}-copy"),
            "Copy command",
            &command.line,
        ));
    let otherwise = command.otherwise.clone().map(|words| {
        let words = text(words).font(TINY).color(look.muted);
        words.wrap_anywhere()
    });
    col().py(3.0).gap(6.0).child(line).children(otherwise)
}

/// Whether the machine is in the person's account. None where the app has no Talia Connect.
/// `tunnels`: how many of the account are in use and how many it may have, where the page says it.
pub(crate) fn connect_row(look: &Look, main: &Main, tunnels: Option<(usize, usize)>) -> Option<El> {
    let shown = main.connect_row()?;
    let button = |key: &'static str, words: &str, press: fn(&mut App)| {
        Button::new(words)
            .variant(Variant::Secondary)
            .size(Size::Micro)
            .build(look.paint())
            .on_press(press)
            .key(key)
            .press_on_return()
    };
    let manage = |words: &str| {
        button("talia-connect-settings", words, |app| {
            if let Some(main) = app.main_mut() {
                main.open_settings(Page::Connect);
            }
        })
    };
    // Only beside a switch, as upstream: without a sign-in, or the right to it, it helps nobody.
    let tunnels = tunnels.filter(|_| matches!(shown.control, Control::Switch { .. }));
    let tunnels = tunnels.map(|(used, limit)| {
        // Where the last press failed for that, the button stands under its words.
        let full = used >= limit && !shown.in_account;
        col()
            .key("talia-connect-tunnels")
            .py(3.0)
            .gap(6.0)
            .child(meter(look, used, limit))
            .children(full.then(|| row().child(manage("Manage tunnels"))))
    });
    let control = match shown.control {
        Control::Nothing => vec![],
        Control::Unknown => vec![text("Not known").font(SMALL).color(look.muted)],
        Control::SignIn => vec![button("connect-sign-in", "Sign in", |app| {
            app.press_connect_switch(true);
        })],
        Control::Waits => vec![button(
            "connect-sign-in-cancel",
            "Cancel",
            App::give_up_connect_switch,
        )],
        Control::Switch { on, ready } => {
            let control = switch(look, on)
                .key("talia-connect")
                .label("Enable Talia Connect");
            vec![if ready {
                control
                    .on_press(move |app: &mut App| app.press_connect_switch(!on))
                    .press_on_return()
            } else {
                control.disabled(true).opacity(0.5)
            }]
        }
    };
    // Why nothing can be pressed yet, when the server has not said what this session may do.
    let note = { shown.note.as_deref() }.or_else(|| main.session_unverified());
    let color = if shown.bad { look.failed } else { look.muted };
    let note = note.map(|note| {
        let words = text(note.to_owned())
            .key("talia-connect-note")
            .font(TINY)
            .color(color)
            .wrap_anywhere();
        let press = if let Some(address) = &shown.more {
            let address = address.clone();
            Some(link_button(
                look,
                "talia-connect-more",
                "More info",
                address,
            ))
        } else if shown.asks {
            let yes = button("talia-connect-unencrypted", "Use it", App::link_unencrypted)
                .label("Switch Talia Connect on without encryption");
            Some(yes)
        } else {
            shown.in_account.then(|| manage("Talia Connect settings"))
        };
        col()
            .key("talia-connect-said")
            .gap(6.0)
            .items_start()
            .child(words)
            .children(press)
    });
    let command = { shown.command.as_ref() }
        .map(|one| command_block(look, "talia-connect-command", one).key("talia-connect-run"));
    // Each has a key, and so has what holds them: none moves another as it comes or goes.
    let below: Vec<El> = [tunnels, command, note].into_iter().flatten().collect();
    let below =
        (!below.is_empty()).then(|| col().key("talia-connect-below").gap(3.0).children(below));
    let row = setting_noted(look, "Talia Connect", &shown.words, below, None, control);
    Some(row.key("talia-connect-row"))
}

/// "Hold webhooks while offline". None without a tunnel that they come by.
fn hold_row(look: &Look, main: &Main) -> Option<El> {
    let shown = main.hold_row()?;
    let on = shown.on;
    let control = switch(look, on)
        .key("hold-webhooks")
        .label("Hold webhook requests while this environment is offline");
    let control = if shown.ready {
        control
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.hold_webhooks(!on);
                }
            })
            .press_on_return()
    } else {
        control.disabled(true).opacity(0.5)
    };
    let note = shown.why.or_else(|| main.session_unverified());
    let note = note.map(|why| text(why).font(TINY).color(look.muted).wrap());
    let title = "Hold webhooks while offline";
    let row = setting_noted(look, title, shown.words, note, None, vec![control]);
    Some(row.key("hold-webhooks-row"))
}

/// "Local network access". None without a tunnel, and where the server cannot do it.
fn at_home_row(look: &Look, main: &Main) -> Option<El> {
    let shown = main.at_home_row()?;
    let on = shown.on;
    let control = switch(look, on)
        .key(AT_HOME)
        .label("Local network access for devices of the Talia Connect account");
    let control = if shown.ready {
        control
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.let_in_at_home(!on);
                }
            })
            .press_on_return()
    } else {
        control.disabled(true).opacity(0.5)
    };
    let note = shown.why.or_else(|| main.session_unverified());
    let note = note.map(|why| text(why).font(TINY).color(look.muted).wrap());
    let title = "Local network access";
    let row = setting_noted(look, title, &shown.words, note, None, vec![control]);
    Some(row.key("account-devices-at-home-row"))
}

/// What is said of "Require approval for new devices": on only where the server has said so.
pub(crate) fn approval_words(main: &Main) -> &'static str {
    match (main.approval_saving(), main.approval_unsure()) {
        (Some(true), _) => "Turning on. Until the server answers, new devices may still get in.",
        (Some(false), _) => "Turning off.",
        (None, _) if main.tunnel_stale() => {
            "No connection to the server: what it has now is not known, new devices may get in."
        }
        (None, true) => "The last change was not confirmed: new devices may get in.",
        (None, false) => {
            "Devices that sign in to your Talia Connect account wait until someone already \
             connected here approves them."
        }
    }
}

/// "Require approval for new devices". None for a server that does not know the setting.
fn approval_row(look: &Look, main: &Main) -> Option<El> {
    const TITLE: &str = "Require approval for new devices";
    // Also before there is a tunnel: whoever wants it has it on before the first device comes.
    let said = main.approval_required()?;
    let saving = main.approval_saving();
    let away = main.tunnel_stale();
    // On only where the server has said so: the next press then turns it on again.
    let on = saving.unwrap_or(said && !main.approval_unsure());
    let words = approval_words(main);
    let may = main.may(talia_native_client::access::WRITE);
    let mut control = switch(look, on)
        .key("connect-device-approval")
        .label("Require approval for new Talia Connect devices");
    if may == Some(true) && saving.is_none() && !away {
        control = control
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.set_approval(!on);
                }
            })
            .press_on_return();
    } else {
        control = control.disabled(true).opacity(0.5);
    }
    let why = match may {
        Some(false) => Some("Your session does not have permission to manage access."),
        _ => main.session_unverified(),
    };
    let note = why.map(|why| text(why).font(TINY).color(look.muted).wrap());
    let row = setting_noted(look, TITLE, words, note, None, vec![control]);
    Some(row.key("connect-device-approval-row"))
}

/// The heading of the shown machine's part of the page, with "Rename…" at its end.
pub(crate) fn machine_heading(look: &Look, main: &Main) -> El {
    let rename = Button::new("Rename…")
        .variant(Variant::Ghost)
        .size(Size::Micro)
        .build(look.paint())
        .on_press(App::ask_to_rename_shown)
        .key("rename-this-machine");
    row()
        .key("this-machine-head")
        .gap(8.0)
        .items_center()
        .child(heading(look, &main.environment))
        .child(el().grow(1.0))
        .child(rename)
}

/// The card, for a server that has said what it is.
pub(crate) fn section(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    main.server_config().loaded().then(|| {
        let icon = icon_row(look, main, layer);
        let mut rows = vec![around(look, main, "environment-icon", icon)];
        rows.push(server_version(look, main, "Version", "access-").key("environment-version"));
        if main.tunnel_offered() {
            rows.push(around(look, main, "preview-tunnel", tunnel_row(look, main)));
        }
        // What is of Talia Connect stands together, at the end.
        rows.extend(
            connect_row(look, main, app.tunnels())
                .map(|row| around(look, main, TALIA_CONNECT, row)),
        );
        rows.extend(
            hold_row(look, main).map(|row| around(look, main, "hold-webhooks-while-offline", row)),
        );
        rows.extend(at_home_row(look, main).map(|row| around(look, main, AT_HOME, row)));
        rows.extend(
            approval_row(look, main).map(|row| around(look, main, "connect-device-approval", row)),
        );
        // The page's heading already names the machine.
        card(look, rows).key("this-machine")
    })
}

const ON: &str = "Run agents on this computer. Turn off to use talia only with other machines.";
const OFF: &str = "Turned off. Agents only run on other machines.";
const TURN_OFF: &str = "talia stops the server it started on this computer and starts no other. \
    Agents and terminals running there stop, and other devices can no longer connect to it. Your \
    projects, history and other machines stay as they are. A server installed as a service keeps \
    running.";
const TURN_ON: &str = "talia starts running a server on this computer again.";

/// "This app": whether it runs a server on this computer. Drawn also when no server answers, as
/// it is the way back.
pub(crate) fn this_app(look: &Look, app: &App) -> Option<El> {
    if !app.local_environment_offered() {
        return None;
    }
    let on = app.local_environment_on();
    let asking = app.local_env.asking;
    let control = switch(look, on)
        .key("local-environment")
        .label("Local environment")
        .on_press(|app: &mut App| {
            let ask = !app.local_env.asking;
            app.ask_local_environment(ask);
        })
        .press_on_return();
    let about = if on { ON } else { OFF };
    let row =
        setting(look, "Local environment", about, None, vec![control]).key("local-environment-row");
    let question = asking.then(|| {
        let (title, words, confirm) = if on {
            ("Turn off local environment?", TURN_OFF, "Turn off")
        } else {
            ("Turn on local environment?", TURN_ON, "Turn on")
        };
        let button = |key: &str, words: &str, variant, press: fn(&mut App)| {
            Button::new(words)
                .variant(variant)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(press)
                .key(key.to_owned())
                .press_on_return()
        };
        let cancel = button(
            "local-environment-cancel",
            "Cancel",
            Variant::Secondary,
            |app| app.ask_local_environment(false),
        );
        let answer = if on {
            button(
                "local-environment-confirm",
                confirm,
                Variant::DestructiveOutline,
                |app| app.set_local_environment(false),
            )
        } else {
            button(
                "local-environment-confirm",
                confirm,
                Variant::Default,
                |app| app.set_local_environment(true),
            )
        };
        col()
            .key("local-environment-question")
            .role("alertdialog")
            .label(title)
            .px(16.0)
            .pb(14.0)
            .gap(8.0)
            .child(text(title).font(SMALL_MEDIUM).color(look.text))
            .child(
                text(words)
                    .font(SMALL)
                    .color(look.muted)
                    .wrap()
                    .label(words),
            )
            .child(row_of(vec![cancel, answer]))
    });
    let body = col()
        .key("local-environment-body")
        .child(row)
        .children(question);
    Some(
        col()
            .key("this-app")
            .gap(10.0)
            .child(heading(look, "This app"))
            .child(card(look, vec![body])),
    )
}

fn row_of(buttons: Vec<El>) -> El {
    rune::row().gap(8.0).children(buttons)
}
