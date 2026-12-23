//! `talia pair --tailscale` (upstream's `resolveTailscalePairingBase`): the
//! https address of the server on the tailnet, publishing it there with
//! Tailscale Serve if it is not yet.
//!
//! **What gives access**: `tailscale serve --bg`, through `talia_tailscale`,
//! makes the server reachable from the tailnet, and the route stays after the
//! command. It is set only while the port is empty, leads to nothing that
//! listens, or is already this server's. Funnel is never switched on. Once a
//! route may be there, standard error says how to remove it, however the
//! command ends.

#[cfg(test)]
mod tests;

use std::time::Duration;

use talia_prims::Clock;
use talia_tailscale::parse::{Target, https_base_url};
use talia_tailscale::{Answerer, Diagnostic, Error, RootHolder, Tailscale};

use crate::complain;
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

/// The command that removes the route of the https port `port`.
fn off(port: u16) -> String {
    format!("tailscale serve --https={port} --set-path=/ off")
}

fn may_be_set(port: u16) -> String {
    format!(
        "A Tailscale Serve route on HTTPS port {port} may have been set; remove it with `{}`.",
        off(port)
    )
}

/// Held while `serve --bg` runs. The request can take effect unanswered: a
/// command that is ended there still says how to remove the route.
struct Asked(Option<u16>);

impl Drop for Asked {
    fn drop(&mut self) {
        if let Some(port) = self.0 {
            complain(&may_be_set(port));
        }
    }
}

/// What answers at `base` after it was published there is not this server.
fn answers_instead(who: &str, base: &str, port: u16) -> Failure {
    Failure::new(format!(
        "{who} answers at {base}, so no pairing code was made. The route is set; remove it with \
         `{}`.",
        off(port)
    ))
}

/// This server stopped answering while it was being published.
pub(super) fn gone(port: u16) -> Failure {
    Failure::new(format!(
        "The server on this data no longer answers, so no pairing code was made. The route on \
         HTTPS port {port} is set; remove it with `{}`.",
        off(port)
    ))
}

fn funnel_note(base: &str, port: u16) -> String {
    format!(
        "Funnel is on for HTTPS port {port}, so {base} is also reachable from the public \
         internet. talia did not switch it on; `tailscale funnel status` shows it."
    )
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
        _ if matches!(error, Error::Timeout { .. }) => Failure::new(format!(
            "`tailscale serve` did not answer in time. {}",
            may_be_set(port)
        )),
        _ => Failure::new(format!(
            "tailscale serve failed for HTTPS port {port}. Run `tailscale serve --https={port} \
             --bg <local-url>` by hand to see why."
        )),
    }
}

/// The server's address on the tailnet.
#[derive(Debug)]
pub(super) struct Reached {
    pub base: String,
    /// What the person should know about it, to be said with the code.
    pub notes: Vec<String>,
    /// Whether this server answered there.
    pub answered: bool,
}

/// The https address on the tailnet's port `port` under which the server of
/// `environment_id` is reached, publishing it there if need be. `probe` says
/// who answers at an address.
pub(super) async fn address(
    tailscale: &Tailscale,
    clock: &dyn Clock,
    probe: &impl AsyncFn(&str) -> Answerer,
    running: &Running,
    environment_id: &str,
    port: u16,
) -> Result<Reached, Failure> {
    let status = tailscale.status().await.map_err(|_| unavailable())?;
    let name = status.magic_dns_name.as_deref();
    let Some((name, base)) = name.and_then(|name| Some((name, https_base_url(name, port)?))) else {
        return Err(Failure::new(
            "This machine has no MagicDNS name. Run `tailscale up` and enable MagicDNS.",
        ));
    };
    // Without the capability `tailscale serve` waits for somebody to enable it.
    if status.https_serve_enabled == Some(false) {
        return Err(https_disabled());
    }
    // A person may have put the port on Funnel; unreadable is told as off.
    let public = async || tailscale.funnel_on(name, port).await.unwrap_or(false);
    // Only where nothing answers, or this server does already.
    match probe(&base).await {
        Answerer::Server(id) if id == environment_id => {
            let note = public().await.then(|| funnel_note(&base, port));
            let notes = note.into_iter().collect();
            return Ok(Reached {
                base,
                notes,
                answered: true,
            });
        }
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
    // `serve --bg` switches Funnel off where it may.
    let was_public = public().await;
    let mut asked = Asked(Some(port));
    let published = tailscale.ensure_serve(&url_host, running.port, port).await;
    asked.0 = None;
    published.map_err(|error| not_published(&error, bound.map(|_| url_host.as_str()), port))?;

    // Said at once, and on standard error: the route stays whatever happens to
    // this command from here on.
    if let RootHolder::Dead(old) = &holder {
        complain(&format!(
            "Note: Tailscale Serve replaced the route to http://{old}, where nothing answered."
        ));
    }
    let remove = off(port);
    complain(&if running.tailscale_serve_port == Some(port) {
        format!(
            "Note: Tailscale Serve now maps {base} to this server, which normally takes the route \
             down when it stops. If the route is left, remove it with `{remove}`."
        )
    } else {
        format!(
            "Note: Tailscale Serve now maps {base} to this server and persists across restarts. \
             Remove it with `{remove}`."
        )
    });
    if public().await {
        complain(&format!("Note: {}", funnel_note(&base, port)));
    } else if was_public {
        complain(&format!(
            "Note: Funnel was on for HTTPS port {port} and is off now."
        ));
    }

    let mut foreign = false;
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            clock.sleep(RETRY).await;
        }
        match probe(&base).await {
            Answerer::Server(id) if id == environment_id => {
                return Ok(Reached {
                    base,
                    notes: Vec::new(),
                    answered: true,
                });
            }
            Answerer::Server(_) => {
                return Err(answers_instead("Another talia server", &base, port));
            }
            last => foreign = last == Answerer::Other,
        }
    }
    // The code is in the link: what answers there would read it.
    if foreign {
        let who = "Something that is not a talia server";
        return Err(answers_instead(who, &base, port));
    }
    let note = "The HTTPS endpoint has not answered yet. First use can take a moment while \
                Tailscale provisions certificates.";
    Ok(Reached {
        base,
        notes: vec![note.to_owned()],
        answered: false,
    })
}
