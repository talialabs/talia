//! A machine asks to join the account with an address, and somebody who is
//! signed in to that account says yes on another device. So no sign-in ever
//! lies on this machine. Upstream: `cloud/HostEnrollment.ts` and
//! `packages/shared/src/hostRequest.ts`.
//!
//! `talia connect --for` files the request and ends. The server asks how it
//! stands (`keeper/asking.rs`) and makes the link once there was a yes, for
//! which the service needs notes that this machine's key has signed. What lies
//! here of a request opens nothing by itself.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use talia_kernel::Env;
use talia_prims::DateTimeUtc;
use talia_prims::js::{self, is_js_whitespace};

use crate::jwt::{self, SigningKey};
use crate::link::{LinkError, issuer, signed};
use crate::service::{Service, ServiceError, View};
use crate::web::Web;

/// What helps when a request has come to nothing.
pub(crate) const AGAIN: &str = "Run `talia connect --for <email>` to ask again.";

/// Crockford's base 32: without the letters that look like others.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Whose account it is. Goes to the service and nowhere else: what is written
/// down or said has [`Address::masked`].
#[derive(Clone, PartialEq, Eq)]
pub struct Address(String);

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Address(..)")
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("Enter a valid email address.")]
pub struct NoAddress;

impl std::str::FromStr for Address {
    type Err = NoAddress;

    /// `ADDRESS_PATTERN`: `^[^\s@]+@[^\s@]+\.[^\s@]+$`.
    fn from_str(text: &str) -> Result<Self, NoAddress> {
        let text = js::trim(text);
        let (name, domain) = text.split_once('@').ok_or(NoAddress)?;
        let has_dot = domain
            .char_indices()
            .any(|(at, letter)| letter == '.' && at > 0 && at + 1 < domain.len());
        let is_one = !name.is_empty()
            && has_dot
            && !domain.contains('@')
            && !text.contains(is_js_whitespace);
        is_one.then(|| Self(text.to_owned())).ok_or(NoAddress)
    }
}

impl Address {
    /// `maskHostRequestAddress`.
    pub(crate) fn masked(&self) -> String {
        let first = self.0.chars().next().filter(|first| *first != '@');
        match (first, self.0.rfind('@')) {
            (Some(first), Some(at)) => format!("{first}***{}", &self.0[at..]),
            _ => "***".to_owned(),
        }
    }
}

/// How a request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Stands {
    Pending,
    Approved,
    /// The yes was used, once and for all.
    Linked,
    Rejected,
    Cancelled,
    Expired,
    /// Only said here: the yes was used, and this machine has no link.
    Failed,
}

impl Stands {
    pub(crate) fn is_open(self) -> bool {
        matches!(self, Self::Pending | Self::Approved)
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Linked => "linked",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
            Self::Failed => "failed",
        }
    }
}

/// What this machine remembers of its request (`LocalHostRequest`). No `Debug`:
/// it says whose account it is for.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostRequest {
    #[serde(rename = "requestId")]
    pub id: String,
    /// Where the account service is.
    pub service: String,
    /// The hash of the key that signs for this machine.
    pub host_key_thumbprint: String,
    pub masked_address: String,
    pub status: Stands,
    pub expires_at: String,
    pub last_error: Option<String>,
    /// [`crate::Files::ends`] when it was made. Any end since then ends it too,
    /// also one that came while no server ran.
    pub ends: u64,
    /// The wish there was then. When there is none any more, an older talia has
    /// ended it, which does not count that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wish: Option<String>,
    /// The process id of the server that asks after it. An older one, which
    /// knows no requests, does not write that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<u32>,
}

impl HostRequest {
    /// What the person compares with what the page or the app shows.
    pub(crate) fn code(&self) -> String {
        code(&self.id, &self.host_key_thumbprint)
    }

    /// As far as this machine's clock can say.
    pub(crate) fn is_over(&self, now: DateTimeUtc) -> bool {
        DateTimeUtc::parse(&self.expires_at).is_some_and(|until| until <= now)
    }
}

/// `hostKeyThumbprint` of a key as SPKI in PEM.
pub(crate) fn thumbprint(pem: &str) -> Option<String> {
    let body = pem.replace("\\n", "\n");
    let body = ["BEGIN", "END"].iter().fold(body, |body, side| {
        body.replace(&format!("-----{side} PUBLIC KEY-----"), "")
    });
    let body: String = body.split(is_js_whitespace).collect();
    let der = STANDARD.decode(body).ok().filter(|der| !der.is_empty())?;
    Some(URL_SAFE_NO_PAD.encode(Sha256::digest(der)))
}

/// `hostRequestCode`: 40 bits, as `7KQ2-M9XD`. The service picks `id` after it
/// has seen the key, so nobody can look for a key with the same code before.
pub(crate) fn code(id: &str, thumbprint: &str) -> String {
    let hash = Sha256::digest(format!("t3-host-request-code-v1:{id}:{thumbprint}"));
    let bits = hash[..5]
        .iter()
        .fold(0, |bits: u64, byte| bits << 8 | u64::from(*byte));
    let letter = |place: u64| {
        let five = usize::try_from(bits >> (35 - 5 * place) & 31).unwrap_or_default();
        char::from(LETTERS[five])
    };
    let half = |from: u64| (from..from + 4).map(letter).collect::<String>();
    format!("{}-{}", half(0), half(4))
}

/// `RelayHostRequestReported`: what this machine says of itself. Whoever
/// approves it reads it as that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reported {
    host_name: String,
    platform: &'static str,
    arch: &'static str,
    version: String,
}

impl Reported {
    pub(crate) fn of(host_name: &str, version: &str) -> Self {
        let (platform, arch) = talia_tunnel::platform();
        let host_name = js::slice(js::trim(host_name), 0, Some(128)).into_owned();
        Self {
            host_name: if host_name.is_empty() {
                "unknown".to_owned()
            } else {
                host_name
            },
            platform,
            arch,
            version: js::slice(version, 0, Some(64)).into_owned(),
        }
    }
}

/// What a note about a request is for. No `Debug`: it has the address.
#[derive(Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Act<'a> {
    Create {
        address: &'a str,
        managed_tunnels_enabled: bool,
        reported: &'a Reported,
    },
    Poll {
        request_id: &'a str,
    },
    Cancel {
        request_id: &'a str,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Claims<'a> {
    iss: &'a str,
    aud: &'a str,
    sub: &'a str,
    jti: String,
    iat: i64,
    exp: i64,
    environment_id: &'a str,
    environment_public_key: String,
    #[serde(flatten)]
    act: Act<'a>,
}

/// This machine, as it speaks to the service without any sign-in. Used by the
/// command and by the server.
pub(crate) struct Asker<'a> {
    pub web: &'a Web,
    pub key: &'a SigningKey,
    pub environment_id: &'a str,
    pub env: &'a Env,
}

impl Asker<'_> {
    /// Good for this service, once and for five minutes.
    fn proof(&self, service: &str, act: Act<'_>) -> Result<String, LinkError> {
        let now = jwt::seconds(DateTimeUtc::now(self.env.clock.as_ref()));
        let claims = Claims {
            iss: &format!("t3-env:{}", self.environment_id),
            aud: issuer(service),
            sub: self.environment_id,
            jti: self.env.uuids.v4(),
            iat: now,
            exp: now + 300,
            environment_id: self.environment_id,
            environment_public_key: self.key.public_pem(),
            act,
        };
        signed(self.key, jwt::HOST_REQUEST, &claims)
    }

    fn service<'a>(&'a self, address: &'a str) -> Service<'a> {
        Service {
            web: self.web,
            address,
        }
    }

    /// Files a request. For the same key and address the service has one, which
    /// it gives again.
    pub(crate) async fn create(
        &self,
        service: &str,
        address: &Address,
        reported: &Reported,
    ) -> Result<View, LinkError> {
        let act = Act::Create {
            address: &address.0,
            managed_tunnels_enabled: true,
            reported,
        };
        let proof = self.proof(service, act)?;
        Ok(self.service(service).create_request(&proof).await?)
    }

    pub(crate) async fn poll(&self, request: &HostRequest) -> Result<View, LinkError> {
        let request_id = &request.id;
        let proof = self.proof(&request.service, Act::Poll { request_id })?;
        let service = self.service(&request.service);
        Ok(service.host_request(request_id, "poll", &proof).await?)
    }

    pub(crate) async fn cancel(&self, request: &HostRequest) -> Result<View, LinkError> {
        let request_id = &request.id;
        let proof = self.proof(&request.service, Act::Cancel { request_id })?;
        let service = self.service(&request.service);
        Ok(service.host_request(request_id, "cancel", &proof).await?)
    }
}

/// How the service says that a request stands, whether that is a yes or a no to
/// what it was asked.
pub(crate) fn said(answer: &Result<View, LinkError>) -> Option<Stands> {
    match answer {
        Ok(view) => Some(view.status),
        Err(error) => ended(error),
    }
}

/// `terminalStatusForRefusal`: how a request ended, if the service says that it
/// did.
pub(crate) fn ended(error: &LinkError) -> Option<Stands> {
    match error {
        LinkError::Service(ServiceError { ended, .. }) => *ended,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn the_code_and_the_rest_are_what_upstream_computes() {
        let recorded = include_str!("../tests/upstream/expected/requests.json");
        let recorded: Value = serde_json::from_str(recorded).unwrap();
        let cases = |name: &str| recorded[name].as_array().unwrap().clone();
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let sizes = ["thumbprints", "codes", "addresses"].map(|name| cases(name).len());
        assert!(sizes.iter().all(|size| *size > 4), "{sizes:?}");
        for case in cases("thumbprints") {
            assert_eq!(
                thumbprint(case["pem"].as_str().unwrap()),
                text(&case["is"]),
                "{case}"
            );
        }
        for case in cases("codes") {
            let given = code(case["id"].as_str().unwrap(), case["key"].as_str().unwrap());
            assert_eq!(Some(given), text(&case["is"]), "{case}");
        }
        for case in cases("addresses") {
            let address = case["address"].as_str().unwrap().parse::<Address>();
            let masked = address.ok().map(|address| address.masked());
            assert_eq!(masked, text(&case["masked"]), "{case}");
        }
    }

    #[test]
    fn an_address_is_not_shown_by_accident() {
        let address: Address = "somebody@example.org".parse().unwrap();
        assert_eq!(format!("{address:?}"), "Address(..)");
    }
}
