//! Where the server can be reached: the card above the permissions of Settings → Sharing & access.
//! As the rows of the web app's machine card (`settings/ConnectionsSettings.tsx`,
//! `AuthorizedClientsSettings.tsx` `ReachableAddressRow`, `SavedEnvironmentRows.tsx`
//! `LocalEnvironmentMcpUrlRow`).
//!
//! The web app has switches for network access and Tailscale only in its own desktop app, which
//! starts the server. This app does not, so it says what is so and where it is changed.

use rune::{El, col, row, text};
use talia_native_client::access::Secret;
use talia_native_client::network::{self, Endpoint, EndpointKind};
use talia_native_parts::button::{Button, Size, Variant};

use crate::access_view::copy;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::preferences_view::around;
use crate::settings_page::{card, setting};

/// The card, if it has anything to say.
pub(crate) fn card_of(look: &Look, main: &Main) -> Option<El> {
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
        let access = setting(look, "Network access", exposure.said(), None, Vec::new())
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
            tailscale_row(look, main)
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
        .px(10.0)
        .h(28.0)
        .radius(8.0)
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
        .min_w(0.0)
        .gap(2.0)
        .child(text("Reachable at").font(TITLE).color(look.text))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(
                    text("The address other devices use.")
                        .font(SMALL)
                        .color(look.muted),
                )
                .children(toggle),
        );
    row()
        .role("group")
        .label("Reachable at")
        .px(16.0)
        .py(14.0)
        .gap(8.0)
        .items_center()
        .child(about)
        .children(well(look, main, "address", &reachable.url))
}

fn endpoint_row(look: &Look, endpoint: &Endpoint, default: bool) -> El {
    let url = endpoint.url.clone();
    let mark = if default {
        row()
            .key("default")
            .px(6.0)
            .radius(6.0)
            .border(1.0, look.link)
            .child(text("Default").font(TINY_MEDIUM).color(look.link))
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
                .child(text(endpoint.audience()).font(TINY).color(look.faint)),
        )
        .child(mark)
}

/// What the server says of Tailscale: its HTTPS address, or how to have one.
fn tailscale_row(look: &Look, main: &Main) -> Option<El> {
    let all = main.server_endpoints();
    let https = all
        .iter()
        .find(|one| one.kind == EndpointKind::TailscaleHttps);
    let row = if let Some(https) = https {
        setting(
            look,
            "Tailscale HTTPS",
            "This server is published on your tailnet through MagicDNS.",
            None,
            well(look, main, "tailscale", &https.url),
        )
    } else if all.iter().any(|one| one.kind == EndpointKind::Tailnet) {
        setting(
            look,
            "Tailscale HTTPS",
            "Start the server with --tailscale-serve to publish it over HTTPS on your tailnet.",
            None,
            Vec::new(),
        )
    } else {
        return None;
    };
    Some(row.role("group").label("Tailscale HTTPS"))
}
