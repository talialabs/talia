//! `talia pair --tailscale` (upstream's `resolveTailscalePairingBase`): the
//! https address of the server on the tailnet, publishing it there with
//! Tailscale Serve if it is not yet.
//!
//! **What gives access**: `tailscale serve --bg`, through `talia_tailscale`,
//! makes the server reachable from the tailnet, and the route stays after the
//! command. It is set only while the port is empty, leads to nothing that
//! listens, or is already this server's. Funnel is never used.

use std::time::Duration;

use talia_prims::Clock;
use talia_tailscale::parse::{Target, https_base_url};
use talia_tailscale::{Answerer, Diagnostic, Error, RootHolder, Tailscale, who_answers};

use crate::failure::Failure;
use crate::server::Running;

/// `TAILSCALE_PROBE_ATTEMPTS`: the first https request may take seconds to
/// provision a certificate.
const ATTEMPTS: u32 = 5;
/// `TAILSCALE_PROBE_RETRY_DELAY`.
const RETRY: Duration = Duration::from_secs(1);

fn unavailable() -> Failure {
    Failure::new("Could not talk to Tailscale. Is tailscaled running? Try `tailscale status`.")
}

fn https_disabled() -> Failure {
    Failure::new(
        "Tailscale Serve is not enabled on your tailnet. Enable HTTPS certificates at \
         https://login.tailscale.com/admin/dns, then run this command again.",
    )
}

fn other_server(port: u16) -> Failure {
    Failure::new(format!(
        "Tailscale Serve on HTTPS port {port} already fronts a different talia server. Pass \
         --tailscale-serve-port to publish this one on another port."
    ))
}

fn occupied(port: u16) -> Failure {
    Failure::new(format!(
        "HTTPS port {port} on the tailnet already serves something that is not a talia server. \
         Pass --tailscale-serve-port to publish this one on another port."
    ))
}

/// Why `serve --bg` did not publish. `bound` is the server's own address, if it
/// has one.
fn not_published(error: &Error, bound: Option<&str>, port: u16) -> Failure {
    match (error.diagnostic(), bound) {
        (Some(Diagnostic::UnsupportedTarget), Some(host)) => Failure::new(format!(
            "This Tailscale install can only proxy to localhost, and the server listens on \
             {host}. Restart it with `--host 127.0.0.1` or `--host 0.0.0.0`, then run this \
             command again."
        )),
        // Only Linux has an operator; elsewhere a refusal needs another fix.
        (Some(Diagnostic::PermissionDenied), _) if cfg!(target_os = "linux") => Failure::new(
            "Tailscale refused the Serve config because this user is not its operator. Run \
             `sudo tailscale set --operator=$USER` once, then run this command again.",
        ),
        _ if matches!(error, Error::HttpsDisabled) => https_disabled(),
        _ => Failure::new(format!(
            "tailscale serve failed for HTTPS port {port}. Run `tailscale serve --https={port} \
             --bg <local-url>` by hand to see why."
        )),
    }
}

/// The https address on the tailnet's port `port` under which the server of
/// `environment_id` is reached, and what the person should know about it.
pub(super) async fn address(
    tailscale: &Tailscale,
    clock: &dyn Clock,
    running: &Running,
    environment_id: &str,
    port: u16,
) -> Result<(String, Vec<String>), Failure> {
    let status = tailscale.status().await.map_err(|_| unavailable())?;
    let name = status.magic_dns_name.as_deref();
    let Some(base) = name.and_then(|name| https_base_url(name, port)) else {
        return Err(Failure::new(
            "This machine has no MagicDNS name. Run `tailscale up` and enable MagicDNS.",
        ));
    };
    // Without the capability `tailscale serve` waits for somebody to enable it.
    if status.https_serve_enabled == Some(false) {
        return Err(https_disabled());
    }
    // Only where nothing answers, or this server does already.
    match who_answers(clock, &base).await {
        Answerer::Server(id) if id == environment_id => return Ok((base, Vec::new())),
        Answerer::Server(_) => return Err(other_server(port)),
        Answerer::Other => return Err(occupied(port)),
        Answerer::Nobody => {}
    }

    // The address Serve proxies to (`resolveTailscaleLocalTarget`): the
    // server's own, or this machine's if it listens on every address.
    let bound = running.host.as_deref();
    let bound = bound.filter(|host| !super::every_address(host));
    let bare = bound.map_or("127.0.0.1", |host| host.trim_matches(['[', ']']));
    let url_host = if bare.contains(':') {
        format!("[{bare}]")
    } else {
        bare.to_owned()
    };
    let target = Target {
        host: bare.to_owned(),
        port: running.port,
    };
    // This machine may not reach its own name: the routes decide, not the probe.
    let holder = tailscale
        .root_holder(port, &target)
        .await
        .map_err(|_| unavailable())?;
    if holder == RootHolder::Other {
        return Err(occupied(port));
    }
    tailscale
        .ensure_serve(&url_host, running.port, port)
        .await
        .map_err(|error| not_published(&error, bound.map(|_| url_host.as_str()), port))?;

    let mut notes = Vec::new();
    if let RootHolder::Dead(old) = &holder {
        notes.push(format!(
            "Tailscale Serve replaced the route to http://{old}, where nothing answered."
        ));
    }
    notes.push(if running.tailscale_serve_port == Some(port) {
        format!(
            "Tailscale Serve now maps {base} to this server, which takes the route down when it \
             stops."
        )
    } else {
        format!(
            "Tailscale Serve now maps {base} to this server and persists across restarts. Remove \
             it with `tailscale serve --https={port} --set-path=/ off`."
        )
    });

    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            clock.sleep(RETRY).await;
        }
        match who_answers(clock, &base).await {
            Answerer::Server(id) if id == environment_id => return Ok((base, notes)),
            Answerer::Server(_) => return Err(other_server(port)),
            Answerer::Nobody | Answerer::Other => {}
        }
    }
    notes.push(
        "The HTTPS endpoint has not answered yet. First use can take a moment while Tailscale \
         provisions certificates."
            .to_owned(),
    );
    Ok((base, notes))
}
