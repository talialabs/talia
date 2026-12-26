//! `talia pair` (upstream's `cli/pair.ts`): a new pairing code for the running
//! server, as a QR code and an address.
//!
//! **What gives access**: the code in what it prints. It also lies in clear in
//! the server's database until it is used or too old, as upstream's does. It is
//! made only once a server answers for this data. With `--tailscale`, the
//! server is also published to the tailnet first ([`tailscale`]). With
//! `--connect`, the address is the one of its Talia Connect tunnel ([`connect`]).

mod connect;
mod tailscale;

use std::sync::Arc;
use std::time::Duration;

use axum::http::Method;
use serde::Deserialize;
use talia_tailscale::{DEFAULT_SERVE_PORT, Tailscale, who_answers};

use crate::access_text::plain;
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
    environment_id: String,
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

/// `--tailscale-serve-port`.
fn serve_port(line: &Line) -> Result<u16, Failure> {
    let Some(text) = line.get("tailscale-serve-port") else {
        return Ok(DEFAULT_SERVE_PORT);
    };
    let port = text.trim().parse().ok().filter(|port| *port > 0);
    port.ok_or_else(|| {
        Failure::new(format!(
            "Invalid value for flag --tailscale-serve-port: \"{text}\". Expected: a port from 1 \
             to 65535."
        ))
    })
}

pub(crate) async fn run(line: &Line, around: &Around) -> Result<(), Failure> {
    // Ctrl+C ends a running `tailscale` too: left alone, it could publish long
    // after.
    server::Stop::watch()?.or(pair(line, around)).await
}

async fn pair(line: &Line, around: &Around) -> Result<(), Failure> {
    let (mut scopes, ttl) = (auth::scopes(line)?, auth::ttl(line)?);
    // Not upstream's: its desktop app has a credential of its own instead.
    if line.switch("administrative") {
        // One of the two would not be what was asked for.
        if line.all("scope").next().is_some() {
            return Err(Failure::new(
                "--administrative grants every scope and cannot be used with --scope.",
            ));
        }
        scopes = talia_auth::administrative_client_scopes();
    }
    if line.switch("connect") {
        connect::check(line, &scopes)?;
    }
    let serve_port = serve_port(line)?;
    let base_dir = server::data_dir(around, line.get("base-dir"))?;
    let none = || {
        let record = base_dir.join("userdata/server-runtime.json");
        Failure::new(format!(
            "No running talia server found.\n  checked {}\nStart one with `talia serve`, or \
             connect this machine with Talia Connect: `talia connect`.",
            record.display()
        ))
    };
    // Without a port the address below would be one nothing listens on.
    let running = server::running(&base_dir)
        .filter(|running| running.port != 0)
        .ok_or_else(none)?;
    // One fixed secret with every right, and no session that could be revoked.
    if line.switch("tailscale") && running.test_session {
        return Err(Failure::new(
            "The running server has a test session instead of sign-in (TALIA_TEST_SESSION), so it \
             is not published to the tailnet. Restart it without that variable.",
        ));
    }
    // What would be published is this server, where the pairing page is not.
    if line.switch("tailscale") && running.dev_url.is_some() {
        return Err(Failure::new(
            "The running server has its web app on a development server (--dev-url), which talia \
             does not publish to the tailnet. Pair without --tailscale.",
        ));
    }
    if line.switch("connect") && running.dev_url.is_some() {
        return Err(connect::with_dev_url());
    }
    let server = describe(around, &running.origin).await.ok_or_else(none)?;
    // Each protocol keeps sign-in in a database of its own.
    let protocol = server.orchestration_protocol_version.unwrap_or(1);
    if protocol != PROTOCOL {
        return Err(Failure::new(format!(
            "The running server ({}) speaks orchestration protocol {protocol}, but this talia \
             speaks {PROTOCOL}. Pair with the matching talia instead.",
            plain(&server.server_version)
        )));
    }
    // Opened before anything is published: the route stays after this command,
    // and must not be left for a code that cannot be made.
    let sessions = server::sessions(around, &base_dir).await?;

    let (address, notes) = if line.switch("tailscale") {
        let clock = &around.env.clock;
        let tailscale = Tailscale::new(Arc::clone(clock));
        let probe = async |url: &str| who_answers(&**clock, url).await;
        let id = &server.environment_id;
        let reached =
            tailscale::address(&tailscale, &**clock, &probe, &running, id, serve_port).await?;
        // A machine may not reach its own name, so silence there is no refusal;
        // the code is made only while this server still answers here.
        if !reached.answered {
            let now = describe(around, &running.origin).await;
            if now.is_none_or(|now| now.environment_id != server.environment_id) {
                return Err(tailscale::gone(serve_port));
            }
        }
        (reached.base, reached.notes)
    } else if line.switch("connect") {
        let address = connect::address(&base_dir, running.pid)?;
        (address, vec![connect::NOTE.to_owned()])
    } else if let Some(address) = running.dev_url.clone() {
        // With a development server the app, and so the pairing page, is there.
        (address, Vec::new())
    } else {
        let address = (around.address)(
            running.host.as_deref(),
            running.port,
            running.private_network_only,
        );
        let note = direct_note(&address, &running);
        (address, note.into_iter().map(str::to_owned).collect())
    };

    let label = auth::label(line).unwrap_or_else(|| "talia pair".to_owned());
    let link = sessions
        .create_pairing_link(scopes, Some(label), ttl)
        .await
        .map_err(|error| server::failed(&error))?;
    let url = auth::pairing_url(&address, &link.credential)
        .ok_or_else(|| Failure::new(format!("{address} is not an address.")))?;
    let code = qr::terminal(&url).unwrap_or_default();
    let notes: String = notes
        .iter()
        .map(|note| format!("\nNote: {}\n", around.named(line, note)))
        .collect();
    print(&format!(
        "Pairing with {} ({}).\n\n{code}\n\nPairing URL: {url}\nApp link: {}\nToken: {}\n\
         Expires: {}\n{notes}",
        plain(&server.label),
        running.origin,
        qr::app_link(&url),
        link.credential,
        link.expires_at.format_iso()
    ));
    Ok(())
}

/// What to say of an address that is not the tailnet's.
fn direct_note(address: &str, running: &server::Running) -> Option<&'static str> {
    if loopback(address) {
        // A server that listens everywhere found no address; one with a `--host`
        // of its own has that instead of `--lan`.
        let everywhere =
            running.private_network_only || running.host.as_deref().is_some_and(every_address);
        Some(if everywhere {
            "No address for other devices was found, so this URL is only reachable from this \
             machine. With Tailscale, run `talia pair --tailscale`."
        } else {
            "This URL is only reachable from this machine. To reach it from your other devices, \
             run `talia up`, or re-run with --tailscale."
        })
    } else if running.private_network_only {
        Some(
            "This URL works only from this machine's local network. From elsewhere, \
             re-run with --tailscale or use Talia Connect.",
        )
    } else {
        None
    }
}
