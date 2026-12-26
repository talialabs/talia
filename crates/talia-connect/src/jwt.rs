//! The signed notes between this server and the account service. Upstream:
//! `packages/shared/src/relayJwt.ts` over Effect's `jose/Jws.ts` and
//! `jose/Jwt.ts`. EdDSA (Ed25519) and nothing else; the names in `typ` keep one
//! kind of note from being taken for another.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair as _, UnparsedPublicKey};
use serde::Serialize;
use serde_json::{Map, Value};
use talia_prims::DateTimeUtc;

pub(crate) const MINT_REQUEST: &str = "t3-cloud-mint+jwt";
pub(crate) const HEALTH_REQUEST: &str = "t3-cloud-health+jwt";
pub(crate) const HOOK_DELIVERY: &str = "t3-relay-hook-delivery+jwt";
pub(crate) const MINT_ANSWER: &str = "t3-env-mint+jwt";
pub(crate) const HEALTH_ANSWER: &str = "t3-env-health+jwt";
pub(crate) const LINK: &str = "t3-env-link+jwt";
pub(crate) const RECOVERY: &str = "t3-env-managed-tunnel-recovery+jwt";
pub(crate) const HOST_REQUEST: &str = "t3-env-host-request+jwt";

/// How far the two clocks may be apart, in seconds.
const TOLERANCE: f64 = 60.0;
/// A note is no good after this long, whatever it says itself, in seconds.
pub(crate) const MAX_AGE: f64 = 300.0;
/// The largest whole number JavaScript counts to.
const SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
/// What DER puts before the 32 bytes of an Ed25519 key (RFC 8410).
const KEY_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];
const PEM_HEAD: &str = "-----BEGIN PUBLIC KEY-----";
const PEM_FOOT: &str = "-----END PUBLIC KEY-----";

/// Notes count in seconds.
pub(crate) fn seconds(time: DateTimeUtc) -> i64 {
    time.millis().div_euclid(1000)
}

/// A key that signs: this server's own.
pub(crate) struct SigningKey(Ed25519KeyPair);

#[derive(Serialize)]
struct Header<'a> {
    alg: &'static str,
    typ: &'a str,
}

impl SigningKey {
    /// `None` when `seed` has not 32 bytes.
    pub(crate) fn from_seed(seed: &[u8]) -> Option<Self> {
        Ed25519KeyPair::from_seed_unchecked(seed).ok().map(Self)
    }

    /// The key others check with, as SPKI in PEM without a line break at its
    /// end.
    pub(crate) fn public_pem(&self) -> String {
        let der = [KEY_PREFIX.as_slice(), self.0.public_key().as_ref()].concat();
        format!("{PEM_HEAD}\n{}\n{PEM_FOOT}", STANDARD.encode(der))
    }

    pub(crate) fn sign(&self, typ: &str, claims: &impl Serialize) -> serde_json::Result<String> {
        let header = talia_json::to_string(&Header { alg: "EdDSA", typ })?;
        let claims = talia_json::to_string(claims)?;
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header),
            URL_SAFE_NO_PAD.encode(claims)
        );
        let signature = URL_SAFE_NO_PAD.encode(self.0.sign(signed.as_bytes()));
        Ok(format!("{signed}.{signature}"))
    }
}

/// A key that checks: the account service's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PublicKey([u8; 32]);

impl PublicKey {
    /// From SPKI in PEM. Line breaks may be written as `\n`, as in a variable
    /// of an environment.
    pub(crate) fn from_pem(pem: &str) -> Option<Self> {
        let pem = pem.replace("\\n", "\n");
        let inner = talia_prims::js::trim(&pem)
            .strip_prefix(PEM_HEAD)?
            .strip_suffix(PEM_FOOT)?;
        let inner: String = inner.split_ascii_whitespace().collect();
        let der = STANDARD.decode(inner).ok()?;
        let key = der.strip_prefix(KEY_PREFIX.as_slice())?;
        key.try_into().ok().map(Self)
    }
}

/// What a note has to be.
pub(crate) struct Expected<'a> {
    pub key: PublicKey,
    pub typ: &'a str,
    pub issuer: &'a str,
    pub audience: &'a str,
    /// Seconds since 1970.
    pub now: i64,
    /// How old it may be, in seconds: [`MAX_AGE`] for most.
    pub max_age: f64,
}

/// The claims of a note that is signed, for this server, and of now.
pub(crate) struct Claims(Map<String, Value>);

impl Claims {
    /// A text, without the white space around it; `None` when nothing is left.
    pub(crate) fn text(&self, name: &str) -> Option<&str> {
        filled(self.0.get(name)?)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Value> {
        self.0.get(name)
    }

    /// A whole number.
    pub(crate) fn whole(&self, name: &str) -> Option<f64> {
        let number = self.0.get(name)?.as_f64()?;
        (number.fract() == 0.0 && number.abs() <= SAFE_INTEGER).then_some(number)
    }
}

/// `TrimmedNonEmptyString`.
pub(crate) fn filled(value: &Value) -> Option<&str> {
    let text = talia_prims::js::trim(value.as_str()?);
    (!text.is_empty()).then_some(text)
}

fn object(segment: &str) -> Option<Map<String, Value>> {
    // As upstream, only the one spelling base64url has: this decoder refuses
    // padding and stray bits.
    let bytes = URL_SAFE_NO_PAD.decode(segment).ok()?;
    match serde_json::from_slice(&bytes).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

/// When a note says it was made, without a look at who signed it.
pub(crate) fn said_time(token: &str) -> Option<i64> {
    let claims = Claims(object(token.split('.').nth(1)?)?);
    let time = claims.whole("iat").filter(|time| *time > 0.0)?;
    #[allow(clippy::cast_possible_truncation)]
    Some(time as i64)
}

fn media_type(typ: &str) -> String {
    let typ = typ.to_lowercase();
    if typ.contains('/') {
        typ
    } else {
        format!("application/{typ}")
    }
}

/// Whether the header is one this server can go by. `crit` and `b64` change
/// what a signature means, so a note with one of them is none.
fn header_fits(header: &Map<String, Value>, typ: &str) -> bool {
    let is_text = |name| header.get(name).is_none_or(Value::is_string);
    !header.contains_key("crit")
        && !header.contains_key("b64")
        && header.get("alg").is_some_and(|alg| alg == "EdDSA")
        && is_text("kid")
        && is_text("cty")
        && header
            .get("typ")
            .and_then(Value::as_str)
            .is_some_and(|found| media_type(found) == media_type(typ))
}

/// The claims of `token`, if the expected one signed it, it is for this server
/// and it is not too old.
///
/// Which of these failed is not told: nobody but the service sends notes here.
pub(crate) fn verify(token: &str, expected: &Expected<'_>) -> Option<Claims> {
    check(token, expected).ok()
}

/// As [`verify`], and why not, in words for the log.
pub(crate) fn check(token: &str, expected: &Expected<'_>) -> Result<Claims, &'static str> {
    let claims = signed(token, expected).ok_or("the service did not sign it, or not for this")?;
    let is = |name: &str, wanted: &str| claims.get(name).is_some_and(|found| found == wanted);
    if !is("iss", expected.issuer) || !is("aud", expected.audience) {
        return Err("it is from another service or for another machine");
    }
    of_now(Claims(claims), expected).ok_or("it is too old, or its times do not fit")
}

/// The claims, if the expected one signed them in a note of the expected kind.
fn signed(token: &str, expected: &Expected<'_>) -> Option<Map<String, Value>> {
    let mut parts = token.split('.');
    let (head, payload, signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || !header_fits(&object(head)?, expected.typ) {
        return None;
    }
    let signature = URL_SAFE_NO_PAD.decode(signature).ok()?;
    let signed = &token[..head.len() + 1 + payload.len()];
    UnparsedPublicKey::new(&ED25519, expected.key.0)
        .verify(signed.as_bytes(), &signature)
        .ok()?;
    object(payload)
}

#[allow(clippy::cast_precision_loss)]
fn of_now(claims: Claims, expected: &Expected<'_>) -> Option<Claims> {
    let not_before = match claims.0.get("nbf") {
        None => f64::MIN,
        Some(time) => time.as_f64()?,
    };
    let (issued, expires) = (claims.whole("iat")?, claims.whole("exp")?);
    claims.text("sub")?;
    claims.text("jti")?;
    let now = expected.now as f64;
    let good = expires > now - TOLERANCE
        && not_before <= now + TOLERANCE
        && issued <= now + TOLERANCE
        && now - issued - TOLERANCE <= expected.max_age;
    good.then_some(claims)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_survives_its_pem() {
        let key = SigningKey::from_seed(&[7; 32]).unwrap();
        let pem = key.public_pem();
        let read = PublicKey::from_pem(&format!("  {}\n", pem.replace('\n', "\\n"))).unwrap();
        assert_eq!(read.0, key.0.public_key().as_ref());
        assert!(PublicKey::from_pem(&pem.replace("PUBLIC", "PRIVATE")).is_none());
        assert!(PublicKey::from_pem("").is_none());
        assert!(SigningKey::from_seed(&[7; 31]).is_none());
    }
}
