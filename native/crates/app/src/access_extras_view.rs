//! The machine's rows of Sharing & access, of the web app's "This machine" section: its icon and
//! the preview tunnel. The rows of the hosted account service (approval of devices, webhooks while
//! offline, agent activity) have nothing behind them here and are not drawn.

use rune::{El, col, el, row, text};
use rune_kit::SelectOption;
use rune_kit::{Button, ButtonVariant, ControlSize};
use talia_native_client::settings::Machine;

use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::preferences_view::around;
use crate::settings_page::{Pick, card, heading, pick, setting, switch};

const ABOUT_TUNNEL: &str = "Lets other devices open this machine's local servers: browser tabs \
    loaded on the device, Open on this device, and port forwarding. Off: browser tabs stream from \
    this machine.";

fn label(kind: Machine) -> &'static str {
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
        Some(false) => "Your session on this environment cannot change its settings.",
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
    let row = setting(look, "Preview tunnel", words, None, vec![control]).key("preview-tunnel-row");
    // The switch keeps its place, and the focus, when the answer about this session arrives.
    let why = match may {
        Some(false) => Some("Your session on this environment cannot change its access."),
        _ => main.session_unverified(),
    };
    let note = why.map(|why| text(why).font(TINY).color(look.muted).wrap());
    col().key("preview-tunnel-place").child(row).children(note)
}

/// The heading of the shown machine's part of the page, with "Rename…" at its end.
pub(crate) fn machine_heading(look: &Look, main: &Main) -> El {
    let rename = Button::new("Rename…")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small)
        .on_press(App::ask_to_rename_shown)
        .build(&look.kit)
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
pub(crate) fn section(look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    main.server_config().loaded().then(|| {
        let icon = icon_row(look, main, layer);
        let mut rows = vec![around(look, main, "environment-icon", icon)];
        if main.tunnel_offered() {
            rows.push(around(look, main, "preview-tunnel", tunnel_row(look, main)));
        }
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
                .control_size(ControlSize::Regular)
                .on_press(press)
                .build(&look.kit)
                .key(key.to_owned())
                .press_on_return()
        };
        let cancel = button(
            "local-environment-cancel",
            "Cancel",
            ButtonVariant::Neutral,
            |app| app.ask_local_environment(false),
        );
        let answer = if on {
            button(
                "local-environment-confirm",
                confirm,
                ButtonVariant::Danger,
                |app| app.set_local_environment(false),
            )
        } else {
            button(
                "local-environment-confirm",
                confirm,
                ButtonVariant::Contrast,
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
