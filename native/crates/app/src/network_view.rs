//! Where the server can be reached: the card above the permissions of Settings → Sharing & access.
//! As the rows of the web app's machine card (`settings/ConnectionsSettings.tsx`,
//! `AuthorizedClientsSettings.tsx` `ReachableAddressRow`, `SavedEnvironmentRows.tsx`
//! `LocalEnvironmentMcpUrlRow`).
//!
//! The web app has switches for network access and Tailscale only in its own desktop app, which
//! starts the server. This one has that of Tailscale, for the server on this computer
//! (`app/tailnet.rs`); of the rest it says what is so and where it is changed.

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::TextInput;
use talia_native_client::access::Secret;
use talia_native_client::connect::PortAtHome;
use talia_native_client::first_run::{Left, Stands, Starts};
use talia_native_client::network::{self, Endpoint, EndpointKind, Exposure};
use talia_native_parts::badge::{Badge, Tone};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::dialog::{self, Dialog};
use talia_native_parts::switch::Switch;
use talia_native_parts::values;

use crate::access_view::copy;
use crate::app::tailnet::{OwnLines, Question, Shown};
use crate::app::{App, Main};
use crate::keys;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::preferences_view::around;
use crate::settings_page::{card, setting};
use crate::sign_in_view::{alert, words};
use crate::updates_view::restarts;

/// With the switch "Local network access" on.
const AT_HOME_TOO: &str = "Only this machine can connect, and at home the devices of its Talia Connect \
    account. Restart with a non-loopback host for remote pairing.";
/// Where it is not known how that stands.
const MAYBE_AT_HOME: &str = "Other devices cannot pair with this server. Whether devices of its Talia \
    Connect account get in over the local network is not known. Restart with a non-loopback host for \
    remote pairing.";

/// How wide the questions about Tailscale are.
const WIDE: f32 = 440.0;

/// The card, if it has anything to say.
pub(crate) fn card_of(look: &Look, app: &App, main: &Main) -> Option<El> {
    let mut rows = Vec::new();
    if let Some(exposure) = main.exposure() {
        let listed = main.network_endpoints();
        if let Some(reachable) = main.reachable() {
            rows.push(reachable_row(look, main, &reachable, listed.len() - 1).key("reachable"));
        } else if main.withholds_addresses() {
            let row = setting(
                look,
                "Reachable at",
                network::WITHHELD_SAID,
                None,
                Vec::new(),
            );
            rows.push(row.key("reachable").role("group").label("Reachable at"));
        }
        let said = match (exposure, main.port_at_home()) {
            (Exposure::ThisMachine, PortAtHome::Open) => AT_HOME_TOO,
            (Exposure::ThisMachine, PortAtHome::Unsure) => MAYBE_AT_HOME,
            (exposure, _) => exposure.said(),
        };
        let access = setting(look, "Network access", said, None, Vec::new())
            .key("network-access")
            .role("group")
            .label("Network access")
            .help(
                "Network exposure changes restart the backend and must be controlled where the \
                 server process is launched.",
            );
        rows.push(around(look, main, "network-access", access));
        if main.addresses_open() && listed.len() > 1 {
            let shown = main.reachable().map(|one| one.url);
            for (index, endpoint) in listed.iter().enumerate() {
                let default = shown.as_deref() == Some(endpoint.url.as_str());
                let entry = endpoint_row(look, endpoint, default);
                rows.push(entry.key(format!("endpoint-{index}")));
            }
        }
        rows.extend(
            tailscale_row(look, app, main)
                .map(|one| around(look, main, "tailscale-https", one.key("tailscale"))),
        );
    }
    if let Some((url, said)) = main.mcp_url() {
        let button = copy(look, main, "copy-mcp", "Copy", "mcp", Secret::new(url));
        let row = setting(look, "MCP URL", &said, None, vec![button])
            .key("mcp-url")
            .role("group")
            .label("MCP URL");
        rows.push(around(look, main, "mcp-url", row));
    } else if main.withholds_connect_address() {
        let said = network::TUNNEL_WITHHELD_SAID;
        let row = setting(look, "MCP URL", said, None, Vec::new());
        rows.push(row.key("mcp-url").role("group").label("MCP URL"));
    }
    (!rows.is_empty()).then(|| card(look, rows))
}

/// An address in a mono well with its copy button.
fn well(look: &Look, main: &Main, what: &str, url: &str) -> Vec<El> {
    let shown = row()
        .key("well")
        .min_w(0.0)
        .max_w(288.0)
        .shrink()
        .px(10.0)
        .h(28.0)
        .radius(values::CONTROL)
        .fill(look.code)
        .items_center()
        .child(
            text(url.to_owned())
                .key("address-text")
                .font(TINY.mono())
                .color(look.text)
                .truncate(),
        );
    let key = format!("copy-{what}");
    let button = copy(look, main, &key, "Copy address", what, Secret::new(url));
    vec![shown, button]
}

fn reachable_row(look: &Look, main: &Main, reachable: &Endpoint, more: usize) -> El {
    let open = main.addresses_open();
    let toggle = (more > 0).then(|| {
        let label = if open {
            "Hide addresses".to_owned()
        } else {
            format!("+{more} more")
        };
        Button::new(&label)
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_addresses();
                }
            })
            .key("more-addresses")
            .expanded(open)
    });
    let about = col()
        .grow(1.0)
        .min_w(160.0)
        .gap(2.0)
        .child(text("Reachable at").font(TITLE).color(look.text))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(
                    text("The address other devices use.")
                        .font(SMALL)
                        .color(look.muted)
                        .wrap()
                        .min_w(0.0)
                        .shrink(),
                )
                .children(toggle),
        );
    // Where it leaves the words no room the address goes under them, as in the other rows.
    let address = row()
        .key("address")
        .min_w(0.0)
        .max_w_full()
        .shrink()
        .gap(8.0)
        .items_center()
        .children(well(look, main, "address", &reachable.url));
    row()
        .role("group")
        .label("Reachable at")
        .px(16.0)
        .py(14.0)
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(about)
        .child(address)
}

fn endpoint_row(look: &Look, endpoint: &Endpoint, default: bool) -> El {
    let url = endpoint.url.clone();
    let mark = if default {
        Badge::new("Default")
            .tone(Tone::Of(look.link))
            .build(look.paint())
            .key("default")
    } else {
        Button::new("Set as default")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.choose_address(&url);
                }
            })
            .key("set-default")
    };
    row()
        .role("group")
        .label(endpoint.label())
        .px(16.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .child(text(endpoint.label()).font(SMALL).color(look.text))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(endpoint.url.clone())
                        .font(TINY.mono())
                        .color(look.muted)
                        .truncate(),
                )
                .child(
                    text(endpoint.audience())
                        .font(TINY)
                        .color(look.faint)
                        .wrap(),
                ),
        )
        .child(mark)
}

/// Tailscale HTTPS: the switch for the server on this computer, and for another one what it says of
/// itself, its address or how to have one.
fn tailscale_row(look: &Look, app: &App, main: &Main) -> Option<El> {
    let all = main.server_endpoints();
    let https = all
        .iter()
        .find(|one| one.kind == EndpointKind::TailscaleHttps);
    let row = if let Some(shown) = app.tailnet_of(app.shown_server()) {
        switched_row(look, app, main, shown, https)
    } else if let Some(https) = https {
        setting(
            look,
            TAILSCALE,
            "This server is published on your tailnet through MagicDNS.",
            None,
            well(look, main, "tailscale", &https.url),
        )
    } else if all.iter().any(|one| one.kind == EndpointKind::Tailnet) {
        setting(
            look,
            TAILSCALE,
            "Start the server with --tailscale-serve to publish it over HTTPS on your tailnet.",
            None,
            Vec::new(),
        )
    } else {
        return None;
    };
    Some(row.role("group").label(TAILSCALE))
}

const TAILSCALE: &str = "Tailscale HTTPS";

fn switched_row(
    look: &Look,
    app: &App,
    main: &Main,
    shown: &Shown,
    https: Option<&Endpoint>,
) -> El {
    let state = &app.tailnet;
    let on = shown.on.is_some();
    // Off stays possible where the administrator does not let it be on.
    let managed = shown.managed.as_deref().filter(|_| !on);
    let locked = match shown.starts {
        Starts::ByHand => Some(
            "This server was started by hand. Start it with --tailscale-serve to publish it over \
             HTTPS on your tailnet.",
        ),
        Starts::App | Starts::Service => managed,
    };
    let said = if state.working() {
        "Restarting the server\u{2026}"
    } else if on && https.is_some() {
        "Everyone on your tailnet can reach this server here. A new device still has to be paired."
    } else if on {
        "Switched on, but not connected."
    } else {
        locked.unwrap_or(
            "Lets everyone on your tailnet reach this server over HTTPS, not the internet. A new \
             device still has to be paired.",
        )
    };
    let why = (on && https.is_none() && !state.working()).then(|| {
        let asking = state.asking_why();
        let label = if asking {
            "Checking\u{2026}"
        } else {
            "See why"
        };
        button(
            look,
            "tailscale-why",
            label,
            Variant::Secondary,
            asking,
            App::ask_why_not_on_tailnet,
        )
    });
    let control = Switch::new(on)
        .build(look.paint())
        .key("tailscale-switch")
        .label(TAILSCALE);
    let control = if locked.is_some() {
        crate::tools_view::managed(control, locked).read_only(true)
    } else if app.may_publish() {
        control.on_press(App::press_tailnet)
    } else {
        control.aria_disabled(true).opacity(0.5).read_only(true)
    };
    let address = https.filter(|_| on);
    let controls = { address.into_iter() }
        .flat_map(|https| well(look, main, "tailscale", &https.url))
        .chain(why)
        .chain([control])
        .collect();
    let below =
        |key: &'static str, why: &str| col().key(key).px(16.0).pb(14.0).child(alert(look, why));
    let left = shown.left.filter(|_| !state.working());
    let left = left.map(|left| below("tailscale-left", &stands(left, shown.on)));
    let problem = { state.problem() }.map(|why| below("tailscale-problem", why));
    col()
        .child(setting(look, TAILSCALE, said, None, controls))
        .children(left)
        .children(problem)
}

/// What a row says of a route from before that is not down yet. A command stands at the end, where no
/// other words run into it.
fn stands(left: Left, on: Option<u16>) -> String {
    let port = left.serve_port;
    let by_hand = format!("tailscale serve --https={port} --set-path=/ off");
    let waits = on.map(|at| format!(" Until it is gone nothing is published on port {at}."));
    let waits = waits.unwrap_or_default();
    match left.stands {
        Some(Stands::OtherNetwork) if on == Some(port) => format!(
            "Tailscale is on another network now. This server is published on port {port} in the \
             one before, and not in this one. To have it here, switch this off while Tailscale is \
             there."
        ),
        Some(Stands::OtherNetwork) => format!(
            "Tailscale is on another network now. The route on port {port} is still set in the one \
             before, and talia takes it down only while Tailscale is there.{waits}"
        ),
        Some(Stands::OtherProgram) => format!(
            "The Tailscale route on port {port} leads to another program now.{waits} Look before \
             you remove it: {by_hand}"
        ),
        Some(Stands::Otherwise) | None => format!(
            "The Tailscale route on port {port} could not be taken down yet, so everyone on your \
             tailnet may still reach this server. It is tried again every half minute.{waits} To \
             take it down yourself: {by_hand}"
        ),
    }
}

fn button(
    look: &Look,
    key: &'static str,
    label: &str,
    variant: Variant,
    off: bool,
    press: fn(&mut App),
) -> El {
    Button::new(label)
        .variant(variant)
        .size(Size::Xs)
        .disabled(off)
        .build(look.paint())
        .on_press(press)
        .key(key)
        .press_on_return()
}

/// The question before the server restarts to be published, or not to be any more.
pub(crate) fn question(look: &Look, app: &App) -> Option<El> {
    let shown = app.tailnet_of(app.shown_server())?;
    let question = app.tailnet.question()?;
    let reads = app.tailnet_reads_the_file();
    let rewrites = match (question.look(), &shown.own_lines) {
        (Some(answer), _) => answer.rewrites.as_deref(),
        (None, OwnLines::Go(said)) => Some(said.as_str()),
        (None, OwnLines::Unknown) if shown.starts == Starts::Service => Some(
            "The service's file is written anew. Whether lines of your own in it go could not be \
             read.",
        ),
        (None, _) => None,
    };
    let (running, continues) = app.interrupted_here();
    let restarts = restarts(running, continues);
    let after = |said: &str, key: &'static str| words(look, said).key(key);
    let rewritten = rewrites.map(|said| after(said, "tailscale-rewrites"));
    let rest = { rewritten.into_iter() }.chain([after(&restarts, "tailscale-restarts")]);
    let answer = |yes: &str, variant, busy| {
        let read =
            |app: &App, tx: &Tx| app.is_tailnet_answer_read(tx.clock(), tx.double_click_interval());
        let answer = keys::act_after("tailscale-yes", yes, read, |app, _| {
            app.answer_tailnet_question();
        });
        answer.variant(variant).busy(busy)
    };
    let (over, key) = ("tailscale-question-backdrop", "tailscale-question");
    let (port, yes) = match question {
        Question::Off => {
            const ENDS: &str = "Devices that use this address cannot reach the server any more.";
            let yes = match reads {
                true => "Checking\u{2026}",
                false => "Restart and disable",
            };
            let aloud: Vec<&str> = [Some(ENDS), rewrites, Some(restarts.as_str())]
                .into_iter()
                .flatten()
                .collect();
            let off = dialog::Question::new(
                over,
                key,
                "Disable Tailscale HTTPS?",
                App::close_tailnet_question,
                ("tailscale-no", "Cancel"),
            );
            let off = off
                .wide(WIDE)
                .shows_bar()
                .words(ENDS)
                .aloud(aloud.join(" "))
                .body(rest);
            let off = off.act(answer(yes, Variant::DestructiveOutline, reads));
            return Some(off.build(look.paint()));
        }
        Question::On { port, .. } if question.checking() => (port, "Checking\u{2026}"),
        Question::On { port, .. } if question.is_ready() => (port, "Restart and enable"),
        Question::On { port, .. } => (port, "Check"),
    };
    let no = Button::new("Cancel")
        .variant(Variant::Secondary)
        .build(look.paint())
        .on_press(App::close_tailnet_question)
        .key("tailscale-no")
        .press_on_return();
    Some(
        Dialog::new(
            over,
            key,
            "Set up Tailscale HTTPS?",
            App::close_tailnet_question,
        )
        .wide(WIDE)
        .words(
            "Everyone on your tailnet can then reach this server at an HTTPS address. It is not \
             opened to the internet, and a new device still has to be paired.",
        )
        .body(published(look, question, port).into_iter().chain(rest))
        .error(question.refused().map(str::to_owned))
        .foot([no])
        .act(answer(yes, Variant::Default, question.checking()))
        .begins_in_body()
        // That threads are interrupted stands last: in a low window one would agree to it unread.
        .shows_bar()
        // Another port that was typed is not lost by a press beside it.
        .closes_outside(question.is_as_offered())
        .build(look.paint()),
    )
}

/// What the question before "on" is about: the port, the address, and what it takes the place of.
fn published(look: &Look, question: &Question, port: &TextEdit) -> Vec<El> {
    let field = col()
        .gap(5.0)
        .child(text("HTTPS port").font(SMALL).color(look.text))
        .child(
            TextInput::new(port)
                .label("HTTPS port")
                .width(None)
                // Never a yes: it would open the server by a second Return, or unread.
                .on_submit(|app: &mut App, _: &mut Tx| app.check_tailnet_port())
                .on_edit(App::tailnet_port)
                .build(&look.kit)
                .key("tailscale-port")
                .autofocus(),
        );
    let answer = question.look();
    let address = answer.and_then(|answer| answer.address.clone());
    let address = address.map(|address| {
        col()
            .key("tailscale-address")
            .gap(2.0)
            .child(text("HTTPS endpoint").font(TINY).color(look.muted))
            .child(text(address).font(SMALL).color(look.text).wrap_anywhere())
    });
    let replaces = answer.and_then(|answer| answer.replaces.as_ref());
    let replaces = replaces.map(|old| {
        let said = format!(
            "Tailscale serves {old} there now. That program does not run, and this takes its place."
        );
        text(said)
            .key("tailscale-replaces")
            .font(SMALL.lh(18.0))
            .color(look.waiting)
            .wrap()
    });
    [field].into_iter().chain(address).chain(replaces).collect()
}
