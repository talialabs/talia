//! What the app on this computer asks before its switch publishes the server
//! (`talia service tailscale`): whether that may be, and at which address. It
//! changes nothing.

use serde::Serialize;
use talia_prims::Clock;

use crate::command::{Diagnostic, Error};
use crate::parse::{Target, https_base_url};
use crate::policy::{self, Places};
use crate::{RootHolder, Tailscale};

/// The answer. Its words are for a person.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Look {
    /// The administrator's policy does not allow it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed: Option<String>,
    /// Why it cannot be published on the port that was asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// Where it would be.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// A route of the port that leads to a program that does not run just now,
    /// and would be replaced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    /// What a change does to lines of somebody's own in the service's unit file,
    /// published or not any more.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rewrites: Option<String>,
}

/// Without a port `tailscale` is not run: on a Mac that alone can bring up a
/// question of the system.
pub async fn look(
    tailscale: &Tailscale,
    places: &Places,
    port: Option<u16>,
    target: &Target,
) -> Look {
    let clock: &dyn Clock = &*tailscale.clock;
    let managed = policy::denial(places, clock).await;
    let mut look = Look {
        managed,
        ..Look::default()
    };
    let Some(port) = port.filter(|_| look.managed.is_none()) else {
        return look;
    };
    match publishable(tailscale, port, target).await {
        Ok((address, replaces)) => {
            look.address = Some(address);
            look.replaces = replaces;
        }
        Err(why) => look.refused = Some(why),
    }
    look
}

async fn publishable(
    tailscale: &Tailscale,
    port: u16,
    target: &Target,
) -> Result<(String, Option<String>), String> {
    let status = tailscale.status().await.map_err(|error| unseen(&error))?;
    if status.running == Some(false) {
        return Err(NOT_RUNNING.to_owned());
    }
    let name = status.magic_dns_name.as_deref();
    let Some(address) = name.and_then(|name| https_base_url(name, port)) else {
        return Err(
            "This computer has no name on your tailnet. Switch on MagicDNS in Tailscale's admin \
             console."
                .to_owned(),
        );
    };
    if status.https_serve_enabled == Some(false) {
        return Err(
            "HTTPS is not enabled on your tailnet. Enable HTTPS certificates at \
             https://login.tailscale.com/admin/dns."
                .to_owned(),
        );
    }
    let unread = || {
        format!(
            "It cannot be read whether Tailscale Funnel is on for port {port}. Funnel would open \
             talia to the whole internet, so nothing is published."
        )
    };
    let (holder, funnel, _) = { tailscale.port(port, target).await }.map_err(|_| unread())?;
    if holder == RootHolder::Other {
        return Err(format!(
            "Tailscale already serves something else on port {port}. Choose another port."
        ));
    }
    match funnel {
        Some(false) => {}
        Some(true) => {
            return Err(format!(
                "Tailscale Funnel is on for port {port}: talia would be open to the whole internet, \
                 not only to your tailnet. Switch Funnel off for this port, or choose another one."
            ));
        }
        None => return Err(unread()),
    }
    let replaces = match holder {
        RootHolder::Dead(old) => Some(old),
        _ => None,
    };
    Ok((address.trim_end_matches('/').to_owned(), replaces))
}

const NOT_RUNNING: &str =
    "Tailscale is not connected on this computer. Open it, sign in, and try again.";

fn unseen(error: &Error) -> String {
    match (error, error.diagnostic()) {
        (Error::Spawn { source, .. }, _) if source.kind() == std::io::ErrorKind::NotFound => {
            "Tailscale was not found on this computer. Install it, sign in, and try again."
                .to_owned()
        }
        (_, Some(Diagnostic::NotRunning | Diagnostic::NotLoggedIn)) => NOT_RUNNING.to_owned(),
        _ => "Tailscale did not say how it is. Open it, and try again.".to_owned(),
    }
}
