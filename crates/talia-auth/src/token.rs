//! The signed tokens: `base64url(claims).base64url(HMAC-SHA256)`.
//! Upstream: `SessionStore.ts`, `PayloadSigner.ts`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::digest::InvalidLength;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Deserializer, Serialize, de};
use sha2::Sha256;
use talia_contracts::TrimmedNonEmptyString;
use talia_contracts::{AuthEnvironmentScope as Scope, ServerAuthSessionMethod};

use crate::check::TicketUse;
use crate::error::{AuthError, Result};

#[derive(Clone)]
pub(crate) struct Signer(Hmac<Sha256>);

/// Keeps a ticket from passing for a session, and the other way round.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SessionKind {
    Session,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TicketKind {
    Websocket,
}

/// What a session token says. Its expiry and its scopes are not the last word:
/// the session's row is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SessionClaims {
    #[serde(deserialize_with = "one_or_two")]
    pub v: u8,
    pub kind: SessionKind,
    pub sid: TrimmedNonEmptyString,
    pub sub: String,
    pub scopes: Vec<Scope>,
    pub method: ServerAuthSessionMethod,
    /// The key the token is bound to. Such a token is no use without a proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jkt: Option<String>,
    /// 1 for a peer link, whose row holds the deadline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plk: Option<u8>,
    pub iat: f64,
    pub exp: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TicketClaims {
    #[serde(deserialize_with = "one")]
    pub v: u8,
    pub kind: TicketKind,
    pub sid: TrimmedNonEmptyString,
    /// Tickets of older clients name no route and fit both.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aud: Option<TicketUse>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jkt: Option<String>,
    pub iat: f64,
    pub exp: f64,
}

fn version<'de, D: Deserializer<'de>>(from: D, allowed: &[u8]) -> Result<u8, D::Error> {
    let version = f64::deserialize(from)?;
    allowed
        .iter()
        .copied()
        .find(|one| f64::from(*one) == version)
        .ok_or_else(|| de::Error::custom("unknown version"))
}

fn one<'de, D: Deserializer<'de>>(from: D) -> Result<u8, D::Error> {
    version(from, &[1])
}

fn one_or_two<'de, D: Deserializer<'de>>(from: D) -> Result<u8, D::Error> {
    version(from, &[1, 2])
}

impl Signer {
    pub(crate) fn new(key: &[u8]) -> Result<Self, InvalidLength> {
        Hmac::new_from_slice(key).map(Self)
    }

    fn mac(&self, payload: &str) -> Hmac<Sha256> {
        self.0.clone().chain_update(payload.as_bytes())
    }

    pub(crate) fn sign(&self, claims: &impl Serialize) -> Result<String> {
        let json = talia_json::to_string(claims).map_err(|_| AuthError::Claims)?;
        let payload = URL_SAFE_NO_PAD.encode(json);
        let signature = URL_SAFE_NO_PAD.encode(self.mac(&payload).finalize().into_bytes());
        Ok(format!("{payload}.{signature}"))
    }

    /// The claims of a token this server signed. Nothing of the token is
    /// decoded before its signature was compared, in constant time.
    fn open<T: for<'de> Deserialize<'de>>(&self, token: &str) -> Result<T> {
        let malformed = AuthError::Invalid("malformed token");
        let Some((payload, signature)) = token.split_once('.') else {
            return Err(malformed);
        };
        if payload.is_empty() || signature.is_empty() || signature.contains('.') {
            return Err(malformed);
        }
        let wrong = AuthError::Invalid("invalid token signature");
        // The engine refuses padding and stray bits, so one signature has one
        // spelling.
        let Ok(signature) = URL_SAFE_NO_PAD.decode(signature) else {
            return Err(wrong);
        };
        if self.mac(payload).verify_slice(&signature).is_err() {
            return Err(wrong);
        }
        URL_SAFE_NO_PAD
            .decode(payload)
            .ok()
            .and_then(|json| talia_json::from_slice(&json).ok())
            .ok_or(AuthError::Invalid("invalid token payload"))
    }

    pub(crate) fn session(&self, token: &str) -> Result<SessionClaims> {
        self.open(token).and_then(|claims: SessionClaims| {
            valid_date(claims.exp)?;
            Ok(claims)
        })
    }

    pub(crate) fn ticket(&self, token: &str) -> Result<TicketClaims> {
        self.open(token).and_then(|claims: TicketClaims| {
            valid_date(claims.exp)?;
            Ok(claims)
        })
    }
}

fn valid_date(millis: f64) -> Result<()> {
    if millis.abs() <= 8.64e15 {
        Ok(())
    } else {
        Err(AuthError::Invalid("invalid `exp` claim"))
    }
}
