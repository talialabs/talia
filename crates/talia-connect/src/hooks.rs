//! The webhooks that reach this machine over the account service: the address
//! that senders are given, and what the service vouches for in a request it
//! passes on. Upstream: `relayHookBaseUrl` in
//! `scheduledTasks/ScheduledTaskService.ts` and
//! `scheduledTasks/RelayDeliveryProof.ts`.
//!
//! SECURITY: anybody can call a hook at the machine's own name and send the
//! service's headers. They count only with a note that the service signed for
//! this machine, this hook and this delivery.

use async_trait::async_trait;
use talia_kernel::{RelayHooks, RelayedDelivery};
use talia_prims::DateTimeUtc;
use tokio::sync::watch;

use crate::feature::Shared;
use crate::files::{FileError, Files, Link};
use crate::jwt::{self, Expected, PublicKey, seconds};

const NOTE: &str = "x-t3-relay-delivery";
const ID: &str = "x-t3-relay-delivery-id";
const RECEIVED_AT: &str = "x-t3-relay-received-at";
/// The service holds a request for a day. In seconds.
const MAX_AGE: f64 = 25.0 * 3600.0;

/// How the service names the way to this machine in the address of a hook: 16
/// hexadecimal digits. Upstream reads them at the end of the tunnel's name; the
/// service ends the machine's own name with the same ones
/// (`managedEndpointHostname`), and that is kept here.
fn key(host: &str) -> Option<&str> {
    let label = host.split('.').next()?;
    let key = label.rsplit('-').next()?;
    let is_digit = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    (key.len() == 16 && key.bytes().all(is_digit)).then_some(key)
}

/// None when its tunnel is closed: the service would hold or lose what comes.
fn address(link: &Link) -> Option<String> {
    link.tunnel.as_ref().filter(|_| !link.revoked)?;
    let key = key(link.host.as_deref()?)?;
    let service = link.service.trim_end_matches('/');
    Some(format!("{service}/v1/hooks/{key}"))
}

pub(crate) struct Hooks(pub Shared);

impl Hooks {
    /// None also when it cannot be read: the hooks work without it.
    async fn read(&self, link: fn(&Files) -> Result<Option<Link>, FileError>) -> Option<Link> {
        let files = self.0.if_started()?.files.clone();
        let link = files.aside(link).await;
        link.unwrap_or_else(|error: FileError| {
            tracing::debug!(%error, "webhooks go without Talia Connect");
            None
        })
    }

    /// Whether the service signed `note` for the request with these `headers`,
    /// or why it does not count.
    async fn vouches(
        &self,
        note: &str,
        hook_id: &str,
        headers: &[(String, String)],
    ) -> Result<RelayedDelivery, &'static str> {
        let (id, received_at) = header(headers, ID)
            .zip(header(headers, RECEIVED_AT))
            .ok_or("the request does not say its id and time")?;
        let asked = self.0.if_started().ok_or("the server has not started")?;
        let link = self.read(Files::link).await;
        let link = link.ok_or("this machine is not linked")?;
        let expected = Expected {
            key: PublicKey::from_pem(&link.service_key).ok_or("the key of the link is none")?,
            typ: jwt::HOOK_DELIVERY,
            issuer: &link.issuer,
            audience: &asked.issuer(),
            now: seconds(DateTimeUtc::now(asked.env.clock.as_ref())),
            max_age: MAX_AGE,
        };
        let claims = jwt::check(note, &expected)?;
        // So that a note cannot be lifted onto another request.
        let names = [
            ("environmentId", asked.environment_id.as_str()),
            ("deliveryId", id),
            ("receivedAt", received_at),
            ("hookId", hook_id),
        ];
        let is_it = |(name, wanted)| claims.text(name) == Some(wanted);
        if !names.into_iter().all(is_it) {
            return Err("it is of another request");
        }
        Ok(RelayedDelivery {
            id: id.to_owned(),
            received_at: received_at.to_owned(),
        })
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let found = headers.iter().find(|(held, _)| held == name);
    found.map(|(_, value)| value.as_str())
}

#[async_trait]
impl RelayHooks for Hooks {
    async fn address(&self) -> Option<String> {
        let open = |files: &Files| Ok(files.link()?.filter(|_| !files.has_own_tunnel()));
        address(&self.read(open).await?)
    }

    fn changes(&self) -> Option<watch::Receiver<()>> {
        Some(self.0.if_started()?.files.link_changes())
    }

    async fn delivery(
        &self,
        hook_id: &str,
        headers: &[(String, String)],
    ) -> Option<RelayedDelivery> {
        let vouched = self.vouches(header(headers, NOTE)?, hook_id, headers).await;
        let refused = |why: &&str| {
            tracing::debug!(
                why,
                "a webhook does not count as passed on by Talia Connect"
            );
        };
        vouched.inspect_err(refused).ok()
    }
}
