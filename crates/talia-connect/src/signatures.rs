//! Signatures for notices on phones, for `talia-notices`. The account service
//! holds the key that the push services know (`connect/service`, patch 0011).
//! It is told which push service, and nothing of who gets a notice or of what
//! is in it.

use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use talia_prims::DateTimeUtc;

use crate::feature::Shared;
use crate::files::{FileError, Files, Link};
use crate::service::{NoSignature, Service};

/// The link with an account that something was left under. Another account, or
/// a link made after one was ended, is another one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account(String);

/// What `Authorization: vapid t=<token>, k=<public key>` takes (RFC 8292). No
/// `Debug`: whoever has the token can send as this service.
pub struct PushSignature {
    /// The service's key as a browser wants it.
    pub public_key: String,
    /// None when only the key was asked for.
    pub token: Option<PushToken>,
    pub account: Account,
}

pub struct PushToken {
    pub token: String,
    pub until: DateTimeUtc,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NoPushSignature {
    #[error("this machine is in no account of Talia Connect")]
    NotLinked,
    #[error("Talia Connect has no key for notices")]
    NoKey,
    #[error("Talia Connect is closed")]
    Closed,
    /// It may work later, and not before `after` if the service said so.
    #[error("Talia Connect did not sign")]
    Away { after: Option<Duration> },
}

/// `talia-connect` provides it.
#[async_trait]
pub trait PushSignatures: Send + Sync {
    /// The account this machine is in now. An error only when that cannot be
    /// read: then nobody knows, and nothing is to be forgotten for it.
    async fn account(&self) -> Result<Option<Account>, NoPushSignature>;

    /// The service's public key, and with `audience`, the origin of a push
    /// service, a signature for that one.
    async fn sign(&self, audience: Option<&str>) -> Result<PushSignature, NoPushSignature>;

    /// This machine as an address of a thread names it. None before the start.
    fn environment_id(&self) -> Option<String>;
}

const AWAY: NoPushSignature = NoPushSignature::Away { after: None };

/// The link that counts: one that is wished for and that the service knows.
fn linked(files: &Files) -> Result<Option<(Link, Account)>, FileError> {
    let link = files.link()?.filter(|link| !link.revoked);
    let (Some(link), Some(_)) = (link, files.wish()?) else {
        return Ok(None);
    };
    let named = serde_json::json!([link.service, link.user, files.ends()?]);
    let hash = Sha256::digest(named.to_string());
    let account = Account(URL_SAFE_NO_PAD.encode(hash));
    Ok(Some((link, account)))
}

/// When a signature ends, by its own words.
fn end(token: &str) -> Option<DateTimeUtc> {
    #[derive(Deserialize)]
    struct Claims {
        exp: i64,
    }
    let claims = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    let Claims { exp } = serde_json::from_slice(&claims).ok()?;
    DateTimeUtc::from_millis(exp.checked_mul(1000)?)
}

pub(crate) struct Signatures(pub Shared);

impl Signatures {
    async fn linked(&self) -> Result<Option<(Link, Account)>, NoPushSignature> {
        let asked = self.0.if_started().ok_or(AWAY)?;
        let found = asked.files.aside(linked).await;
        found.map_err(|error| {
            tracing::warn!(%error, "no notices: the link cannot be read");
            AWAY
        })
    }
}

#[async_trait]
impl PushSignatures for Signatures {
    async fn account(&self) -> Result<Option<Account>, NoPushSignature> {
        Ok(self.linked().await?.map(|(_, account)| account))
    }

    async fn sign(&self, audience: Option<&str>) -> Result<PushSignature, NoPushSignature> {
        let found = self.linked().await?;
        let (link, account) = found.ok_or(NoPushSignature::NotLinked)?;
        let clients = self.0.if_clients().ok_or(AWAY)?;
        let service = Service {
            web: &clients.linker.web,
            address: &link.service,
        };
        let machine = clients.linker.machine(&link);
        let given = service.push_signature(&machine, audience).await;
        let given = given.map_err(|why| match why {
            NoSignature::Unlinked => NoPushSignature::NotLinked,
            NoSignature::NoKey => NoPushSignature::NoKey,
            NoSignature::Closed => NoPushSignature::Closed,
            NoSignature::Away(error) => {
                tracing::debug!(%error, "no signature for notices");
                NoPushSignature::Away { after: error.after }
            }
        })?;
        let token = match (audience, given.signature) {
            (None, _) => None,
            (Some(_), Some(token)) => {
                let until = end(&token).ok_or(AWAY)?;
                Some(PushToken { token, until })
            }
            (Some(_), None) => return Err(AWAY),
        };
        Ok(PushSignature {
            public_key: given.public_key,
            token,
            account,
        })
    }

    fn environment_id(&self) -> Option<String> {
        Some(self.0.if_started()?.environment_id.clone())
    }
}
