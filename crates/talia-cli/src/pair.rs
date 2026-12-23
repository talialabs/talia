//! `talia pair` (upstream's `cli/pair.ts`, without Tailscale Serve): a new
//! pairing code for the running server, as a QR code and an address.
//!
//! **What gives access**: the code in what it prints. It also lies in clear in
//! the server's database until it is used or too old, as upstream's does. It is
//! made only once a server answers for this data.

use std::time::Duration;

use axum::http::Method;
use serde::Deserialize;

use crate::failure::Failure;
use crate::spec::Line;
use crate::{Around, auth, http, print, qr, server};

/// `PAIR_PROBE_TIMEOUT`.
const PROBE: Duration = Duration::from_millis(2500);
/// The orchestration protocol whose data this program writes.
const PROTOCOL: u32 = 2;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Descriptor {
    label: String,
    server_version: String,
    orchestration_protocol_version: Option<u32>,
}

/// Who answers at `origin`, if a server does.
async fn describe(around: &Around, origin: &str) -> Option<Descriptor> {
    let clock = &*around.env.clock;
    let path = "/.well-known/t3/environment";
    let asked = http::request(clock, origin, Method::GET, path, &[], None);
    let answer = talia_prims::timeout(clock, PROBE, asked).await?.ok()?;
    let said = answer.status.is_success().then_some(answer.body)?;
    serde_json::from_slice(&said).ok()
}

fn every_address(host: &str) -> bool {
    let unspecified = |address: std::net::IpAddr| address.is_unspecified();
    host.is_empty() || host.parse().is_ok_and(unspecified)
}

fn loopback(address: &str) -> bool {
    let Ok(url) = url::Url::parse(address) else {
        return false;
    };
    match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(address)) => address.is_loopback(),
        Some(url::Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    if line.switch("tailscale") {
        return Err(Failure::new(
            "talia does not set up Tailscale Serve yet. Pair without --tailscale.",
        ));
    }
    let (scopes, ttl) = (auth::scopes(line)?, auth::ttl(line)?);
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let none = || {
        let record = base_dir.join("userdata/server-runtime.json");
        Failure::new(format!(
            "No running talia server found.\n  checked {}\nStart one with `talia serve`.",
            record.display()
        ))
    };
    // Without a port the address below would be one nothing listens on.
    let running = server::running(&base_dir)
        .filter(|running| running.port != 0)
        .ok_or_else(none)?;
    let server = describe(around, &running.origin).await.ok_or_else(none)?;
    // Each protocol keeps sign-in in a database of its own.
    let protocol = server.orchestration_protocol_version.unwrap_or(1);
    if protocol != PROTOCOL {
        return Err(Failure::new(format!(
            "The running server ({}) speaks orchestration protocol {protocol}, but this talia \
             speaks {PROTOCOL}. Pair with the matching talia instead.",
            server.server_version
        )));
    }

    // With a development server the app, and so the pairing page, is there.
    let address = running.dev_url.clone().unwrap_or_else(|| {
        (around.address)(
            running.host.as_deref(),
            running.port,
            running.private_network_only,
        )
    });
    let note = if loopback(&address) {
        // A server that listens everywhere found no address; one with a `--host`
        // of its own has that instead of `--lan`.
        let everywhere =
            running.private_network_only || running.host.as_deref().is_some_and(every_address);
        Some(if everywhere {
            "No address for other devices was found, so this URL is only reachable from this \
             machine."
        } else {
            "This URL is only reachable from this machine. To reach it from your other devices, \
             restart the server with --lan and without --host."
        })
    } else if running.private_network_only {
        Some("This URL works only from this machine's local network.")
    } else {
        None
    };

    let label = auth::label(line).unwrap_or_else(|| "talia pair".to_owned());
    let link = server::sessions(around, &base_dir)
        .await?
        .create_pairing_link(scopes, Some(label), ttl)
        .await
        .map_err(|error| server::failed(&error))?;
    let url = auth::pairing_url(&address, &link.credential)
        .ok_or_else(|| Failure::new(format!("{address} is not an address.")))?;
    let code = qr::terminal(&url).unwrap_or_default();
    let note = note.map_or_else(String::new, |note| format!("\nNote: {note}\n"));
    print(&format!(
        "Pairing with {} ({}).\n\n{code}\n\nPairing URL: {url}\nApp link: {}\nToken: {}\n\
         Expires: {}\n{note}",
        server.label,
        running.origin,
        qr::app_link(&url),
        link.credential,
        link.expires_at.format_iso()
    ));
    Ok(())
}
