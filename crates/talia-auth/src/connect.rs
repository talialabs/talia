//! Devices that come through Talia Connect. The account service asks this
//! server for a code for one device's key, and hands it to that device, which
//! trades it here for a session. Upstream: `EnvironmentAuth.issueConnectCredential`
//! and `approveConnectDevice`.
//!
//! The service vouches for the account, this server decides about the device:
//! with approval on, a key that is not known here gets a code that is worth
//! nothing until somebody who manages access here has approved the device.

use std::sync::Arc;

use async_trait::async_trait;
use talia_prims::DateTimeUtc;
use talia_store::WriteTx;

use crate::changes::Change;
use crate::core::{Core, MINUTE, later, live};
use crate::error::Result;
use crate::rows::{self, Client, Link};
use crate::scopes;
use crate::service::Service;

/// Sessions and codes of these devices (`CLOUD_CONNECT_SUBJECT`).
pub(crate) const CONNECT_SUBJECT: &str = "cloud-connect";
/// The device comes with it at once.
const CODE_TTL: i64 = 2 * MINUTE;
/// Long enough for somebody to notice the request and approve it.
const WAITING_TTL: i64 = 10 * MINUTE;

/// A device that the account service vouches for.
#[derive(Clone, Copy, Debug)]
pub struct ConnectDevice<'a> {
    /// The thumbprint of its key: nobody else can use the code.
    pub key: &'a str,
    /// What its session is called in the list of clients.
    pub label: &'a str,
    /// Whether a device that is not known here has to be approved first.
    pub ask: bool,
    /// Which link of this server the service asked by, as `ConnectOutage::link` names it.
    pub link: &'a str,
}

/// What lets the device in, once. No `Debug`: it holds the code.
pub struct ConnectCode {
    pub credential: String,
    pub expires_at: DateTimeUtc,
}

/// The code could not be made; the log says why.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the code for the device could not be made")]
pub struct NoConnectCode;

/// Makes the codes. `talia-auth` provides it.
#[async_trait]
pub trait ConnectCodes: Send + Sync {
    /// The caller has checked that the account service asked for it, and that
    /// it is the service and the account this server is linked with.
    async fn connect_code(&self, device: ConnectDevice<'_>) -> Result<ConnectCode, NoConnectCode>;

    /// This server is linked by `link` now, as `ConnectOutage::link` names it, or no longer. What
    /// goes on without the service by another link ends at once.
    async fn linked_by(&self, _link: Option<&str>) {}
}

impl Core {
    /// A device that waits already gets the code it has, also after it was
    /// refused: that one stays good for nothing until it expires, so a device
    /// that asks again and again asks nobody.
    pub(crate) fn connect_code(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        key: String,
        label: String,
        ask: bool,
        by: &str,
    ) -> Result<ConnectCode> {
        let now = self.now();
        let waits = ask && !rows::is_trusted(tx, &key)?;
        if waits && let Some((credential, expires_at)) = rows::waiting_code(tx, &key, now)? {
            return Ok(ConnectCode {
                credential,
                expires_at,
            });
        }
        let ttl = if waits { WAITING_TTL } else { CODE_TTL };
        let link = Link {
            id: self.env.uuids.v4(),
            scopes: scopes::standard(),
            subject: CONNECT_SUBJECT.to_owned(),
            label: Some(label),
            proof_key: Some(key),
            created_at: now,
            expires_at: later(now, ttl),
            consumed_at: None,
            revoked_at: None,
            needs_approval: waits,
            approved: false,
            requested_client: None,
        };
        self.note_yes(tx, &link.id, by)?;
        let code = self.keep_code(tx, link, self.random_code())?;
        Ok(ConnectCode {
            credential: code.credential,
            expires_at: code.link.expires_at,
        })
    }

    /// Notes who asks, for whoever approves it. One that was approved in the
    /// meantime is not shown as waiting again.
    pub(crate) fn device_waits(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        link: &str,
        client: &Client,
    ) -> Result<()> {
        if rows::set_requested_client(tx, link, client)?
            && let Some(link) = rows::active_link(tx, link, self.now())?
        {
            self.announce(tx, vec![Change::LinkUpserted(link)]);
        }
        Ok(())
    }

    /// Trusts the device that waits with the code `link`; its next try works.
    /// `caller` is checked again in here: a session revoked a moment ago must
    /// not leave a trusted device behind.
    pub(crate) fn approve_device(
        self: &Arc<Self>,
        tx: &mut WriteTx<'_>,
        caller: &str,
        link: &str,
    ) -> Result<bool> {
        live(tx, caller, self.now())?;
        let approved = rows::trust_waiting_device(tx, link, self.now())?;
        if approved {
            let changes = vec![Change::LinkRemoved(link.to_owned()), Change::DevicesChanged];
            self.announce(tx, changes);
        }
        Ok(approved)
    }
}

#[async_trait]
impl ConnectCodes for Service {
    async fn connect_code(&self, device: ConnectDevice<'_>) -> Result<ConnectCode, NoConnectCode> {
        let (key, label) = (device.key.to_owned(), device.label.to_owned());
        let (ask, link) = (device.ask, device.link.to_owned());
        let made = match self.auth() {
            Ok(auth) => {
                auth.write(move |core, tx| core.connect_code(tx, key, label, ask, &link))
                    .await
            }
            Err(error) => Err(error),
        };
        made.map_err(|error| {
            tracing::error!(%error, "could not make a code for a device of Talia Connect");
            NoConnectCode
        })
    }

    async fn linked_by(&self, link: Option<&str>) {
        let Ok(auth) = self.auth() else {
            return;
        };
        let link = link.map(str::to_owned);
        let ended = auth.write(move |core, tx| core.end_outlasting(tx, link.as_deref()));
        if let Err(error) = ended.await {
            tracing::error!(%error, "could not end what went on without Talia Connect");
        }
    }
}
