//! The signed tokens: `base64url(claims).base64url(HMAC-SHA256)`.
//! Upstream: `SessionStore.ts`, `PayloadSigner.ts`.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::digest::InvalidLength;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Deserializer, Serialize, de};
use sha2::Sha256;
use talia_contracts::TrimmedNonEmptyString;
use talia_contracts::{AuthEnvironmentScope as Scope, RuntimeMode, ServerAuthSessionMethod};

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
/// the session's row is. The scopes are those that the session was made with, also
/// in a renewed token: `Verified::pressed` goes by that.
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
    /// How far an agent's session may go. talia makes none and accepts none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rtc: Option<RuntimeMode>,
    /// 1 for a peer link, whose row holds the deadline.
    #[serde(
        default,
        deserialize_with = "one_if_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub plk: Option<u8>,
    /// 1 for a session that renews. Signed, so no other can.
    #[serde(
        default,
        deserialize_with = "one_if_present",
        skip_serializing_if = "Option::is_none"
    )]
    pub rnw: Option<u8>,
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

fn one_if_present<'de, D: Deserializer<'de>>(from: D) -> Result<Option<u8>, D::Error> {
    one(from).map(Some)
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

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn signer() -> Signer {
        Signer::new(b"one key").unwrap()
    }

    fn session() -> Value {
        json!({
            "v": 1, "kind": "session", "sid": "s", "sub": "one-time-token",
            "scopes": ["access:read"], "method": "bearer-access-token", "iat": 1, "exp": 2,
        })
    }

    fn ticket() -> Value {
        json!({ "v": 1, "kind": "websocket", "sid": "s", "iat": 1, "exp": 2 })
    }

    fn with(mut claims: Value, key: &str, value: Value) -> Value {
        claims[key] = value;
        claims
    }

    fn why<T>(result: Result<T>) -> &'static str {
        match result {
            Err(AuthError::Invalid(why)) => why,
            _ => panic!("the token was accepted"),
        }
    }

    #[test]
    fn a_signed_token_is_read_back() {
        let claims = signer()
            .session(&signer().sign(&session()).unwrap())
            .unwrap();
        assert_eq!(
            serde_json::to_value(claims).unwrap()["scopes"],
            json!(["access:read"])
        );
        let claims = signer().ticket(&signer().sign(&ticket()).unwrap()).unwrap();
        assert_eq!(claims.aud, None);
    }

    #[test]
    fn a_token_changed_anywhere_is_refused() {
        let token = signer().sign(&session()).unwrap();
        for at in 0..token.len() {
            for other in ['A', 'B', '.', '=', '\u{e9}'] {
                let mut changed: Vec<char> = token.chars().collect();
                if changed[at] == other {
                    continue;
                }
                changed[at] = other;
                let changed: String = changed.into_iter().collect();
                assert!(signer().session(&changed).is_err(), "{at} {other}");
            }
        }
        for changed in [
            format!("{token}A"),
            format!("{token}="),
            format!("{token}."),
            format!("{token}.{token}"),
            format!(" {token}"),
            token[..token.len() - 1].to_owned(),
            token.split('.').next().unwrap().to_owned(),
            format!("{}.", token.split('.').next().unwrap()),
            format!(".{}", token.split('.').nth(1).unwrap()),
            String::new(),
            ".".to_owned(),
        ] {
            assert!(signer().session(&changed).is_err(), "{changed}");
        }
    }

    #[test]
    fn another_key_is_refused() {
        let token = Signer::new(b"other key").unwrap().sign(&session()).unwrap();
        assert_eq!(why(signer().session(&token)), "invalid token signature");
    }

    #[test]
    fn a_ticket_is_no_session_and_a_session_no_ticket() {
        let ticket = signer().sign(&ticket()).unwrap();
        assert_eq!(why(signer().session(&ticket)), "invalid token payload");
        let session = signer().sign(&session()).unwrap();
        assert_eq!(why(signer().ticket(&session)), "invalid token payload");
        // Even with every claim of the other.
        let both = signer().sign(&with(self::session(), "kind", json!("websocket")));
        assert_eq!(
            why(signer().session(&both.unwrap())),
            "invalid token payload"
        );
    }

    #[test]
    fn signed_claims_that_make_no_sense_are_refused() {
        for claims in [
            with(session(), "v", json!(3)),
            with(session(), "sid", json!(" ")),
            with(session(), "scopes", json!(["everything"])),
            with(session(), "method", json!("password")),
            with(session(), "exp", json!("tomorrow")),
            with(session(), "exp", json!(1e300)),
            json!([]),
            json!(null),
        ] {
            let token = signer().sign(&claims).unwrap();
            assert!(signer().session(&token).is_err(), "{claims}");
        }
        let token = signer().sign(&with(ticket(), "aud", json!("mcp"))).unwrap();
        assert!(signer().ticket(&token).is_err());
    }
}
