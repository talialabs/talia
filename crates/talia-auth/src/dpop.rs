//! Proofs of possession (DPoP, RFC 9449). A token bound to a key of the device
//! is only good with a signature of that key over the request it comes with,
//! so a copy of the token alone is worth nothing; and a signature counts once,
//! also across a restart. Upstream: `packages/shared/src/dpop.ts`,
//! `auth/dpop.ts`, `auth/replayMarkers.ts`.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use axum::http::Extensions;
use base64::Engine;
use base64::alphabet;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig, URL_SAFE_NO_PAD};
use p256::ecdsa::signature::hazmat::PrehashVerifier;
use p256::ecdsa::{Signature, VerifyingKey};
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use talia_prims::{DateTimeUtc, UuidSource, js};

use crate::files;

/// How far a proof's `iat` may be from this server's clock, either way, in
/// seconds.
const MAX_SKEW: i64 = 300;
/// A marker only matters while its proof passes the time check.
const MARKER_AGE: Duration = Duration::from_hours(24);
const MARKER_PREFIX: &str = "dpop-proof-";
/// The largest whole number JavaScript counts to.
const SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
/// For text whose padding was cut off. Stray bits in the last character are let
/// be, as Effect lets them.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

/// Why a proof was refused, as the client is told it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    InvalidProof,
    TimeWindow,
    KeyMismatch,
    RequestMismatch,
    TokenMismatch,
    Replay,
}

impl Failure {
    pub(crate) fn wire(self) -> &'static str {
        match self {
            Self::InvalidProof => "invalid_proof",
            Self::TimeWindow => "time_window",
            Self::KeyMismatch => "key_mismatch",
            Self::RequestMismatch => "request_mismatch",
            Self::TokenMismatch => "token_mismatch",
            Self::Replay => "replay",
        }
    }
}

/// Why, for the client and for the log.
pub(crate) type Refused = (Failure, &'static str);

/// What a proof has to be about.
pub(crate) struct Expected<'a> {
    pub method: &'a str,
    /// Without query and fragment.
    pub url: &'a str,
    /// Seconds since 1970.
    pub now: i64,
    /// The key it has to be signed with, if the request is already tied to one.
    pub key: Option<&'a str>,
    /// The token or ticket it comes with.
    pub token: Option<&'a str>,
}

/// A proof that is good but for one thing not looked at yet: whether it was
/// used before.
#[derive(Clone)]
pub(crate) struct Proof {
    /// The thumbprint of the key that signed it (RFC 7638).
    pub thumbprint: String,
    jti: String,
    iat: i64,
}

impl Proof {
    /// The name of its marker, upstream's.
    fn marker(&self) -> String {
        let key = Sha256::digest(format!("{}:{}", self.thumbprint, self.jti));
        format!("{MARKER_PREFIX}{}.bin", URL_SAFE_NO_PAD.encode(key))
    }
}

/// The public key in a proof's header, in the order its thumbprint takes it.
#[derive(Serialize)]
struct Jwk<'a> {
    crv: &'a str,
    kty: &'a str,
    x: &'a str,
    y: &'a str,
}

struct Claims {
    htm: String,
    htu: String,
    jti: String,
    iat: i64,
    ath: Option<String>,
}

/// Effect's `Base64Url.decodeString`: line breaks and right padding are let be.
fn decode_text(value: &str) -> Option<String> {
    let value: String = value
        .chars()
        .filter(|c| !matches!(c, '\r' | '\n'))
        .collect();
    let bare = value.trim_end_matches('=');
    let padding = value.len() - bare.len();
    if padding > 2 || (padding > 0 && !value.len().is_multiple_of(4)) {
        return None;
    }
    let bytes = LENIENT.decode(bare).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

fn object(text: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(text) {
        Ok(Value::Object(object)) => Some(object),
        _ => None,
    }
}

fn filled<'a>(object: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    let text = object.get(name)?.as_str()?;
    (!text.is_empty()).then_some(text)
}

/// The coordinates of the P-256 key in a header of an ES256 proof. One that
/// gives its private key away is refused.
fn key_of(header: &str) -> Option<(String, String)> {
    let header = object(header)?;
    if header.get("typ")? != "dpop+jwt" || header.get("alg")? != "ES256" {
        return None;
    }
    let jwk = header.get("jwk")?.as_object()?;
    if jwk.contains_key("d") || jwk.get("kty")? != "EC" || jwk.get("crv")? != "P-256" {
        return None;
    }
    Some((filled(jwk, "x")?.to_owned(), filled(jwk, "y")?.to_owned()))
}

#[allow(clippy::cast_possible_truncation)]
fn claims_of(payload: &str) -> Option<Claims> {
    let payload = object(payload)?;
    let iat = payload
        .get("iat")?
        .as_f64()
        .filter(|iat| iat.fract() == 0.0 && iat.abs() <= SAFE_INTEGER)?;
    let ath = match payload.get("ath") {
        None => None,
        Some(Value::String(ath)) => Some(ath.clone()),
        Some(_) => return None,
    };
    Some(Claims {
        htm: filled(&payload, "htm")?.to_owned(),
        htu: filled(&payload, "htu")?.to_owned(),
        jti: filled(&payload, "jti")?.to_owned(),
        iat: iat as i64,
        ath,
    })
}

fn hash(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(text))
}

/// Whether the key at `x` and `y` signed `signed`. All three are spelt the one
/// way base64url has. A signature with a high `s` counts, as upstream counts it.
fn is_signed(signed: &str, signature: &str, x: &str, y: &str) -> bool {
    let bytes = |text: &str| URL_SAFE_NO_PAD.decode(text).ok();
    let (Some(x), Some(y), Some(signature)) = (bytes(x), bytes(y), bytes(signature)) else {
        return false;
    };
    if x.len() != 32 || y.len() != 32 {
        return false;
    }
    let point = [[4].as_slice(), &x, &y].concat();
    let (Ok(key), Ok(signature)) = (
        VerifyingKey::from_sec1_bytes(&point),
        Signature::from_slice(&signature),
    ) else {
        return false;
    };
    key.verify_prehash(&Sha256::digest(signed), &signature)
        .is_ok()
}

/// Everything about a proof but whether it was used before, in upstream's
/// order: the first thing wrong is the one told.
pub(crate) fn verify(proof: &str, expected: &Expected<'_>) -> Result<Proof, Refused> {
    let refused = |why| Err((Failure::InvalidProof, why));
    if js::trim(proof).is_empty() {
        return refused("missing DPoP proof");
    }
    let parts: Vec<&str> = proof.split('.').collect();
    let &[header, payload, signature] = parts.as_slice() else {
        return refused("a DPoP proof that is not a compact JWT");
    };
    if header.is_empty() || payload.is_empty() || signature.is_empty() {
        return refused("a DPoP proof that is not a compact JWT");
    }
    let Some((x, y)) = decode_text(header).and_then(|text| key_of(&text)) else {
        return refused("invalid DPoP JWT header");
    };
    let Some(claims) = decode_text(payload).and_then(|text| claims_of(&text)) else {
        return refused("invalid DPoP JWT payload");
    };
    let jwk = Jwk {
        crv: "P-256",
        kty: "EC",
        x: &x,
        y: &y,
    };
    let Ok(jwk) = talia_json::to_string(&jwk) else {
        return refused("invalid DPoP JWT header");
    };
    let thumbprint = hash(&jwk);
    if expected.key.is_some_and(|key| key != thumbprint) {
        return Err((Failure::KeyMismatch, "DPoP key thumbprint mismatch"));
    }
    if claims.htm.to_uppercase() != expected.method.to_uppercase() {
        return Err((Failure::RequestMismatch, "DPoP method mismatch"));
    }
    if claims.htu != expected.url {
        return Err((Failure::RequestMismatch, "DPoP URL mismatch"));
    }
    if expected
        .token
        .is_some_and(|token| claims.ath != Some(hash(token)))
    {
        return Err((Failure::TokenMismatch, "DPoP access token hash mismatch"));
    }
    let signed = &proof[..header.len() + 1 + payload.len()];
    if !is_signed(signed, signature, &x, &y) {
        return refused("invalid DPoP signature");
    }
    if (expected.now - claims.iat).abs() > MAX_SKEW {
        let why = "DPoP proof is outside the allowed time window";
        return Err((Failure::TimeWindow, why));
    }
    Ok(Proof {
        thumbprint,
        jti: claims.jti,
        iat: claims.iat,
    })
}

/// Writes down in `secrets` that a proof was used; false if it was already.
pub(crate) fn record(
    secrets: &Path,
    proof: &Proof,
    now: DateTimeUtc,
    uuids: &dyn UuidSource,
) -> io::Result<bool> {
    // Without the proof's id, which a device chooses and can make very long:
    // the file's name holds its hash.
    let contents = format!(
        "thumbprint={}\niat={}\nconsumedAt={}",
        proof.thumbprint,
        proof.iat,
        now.format_iso()
    );
    files::publish(&secrets.join(proof.marker()), contents.as_bytes(), uuids)
}

/// Removes the markers whose proofs the time check refuses by itself.
pub(crate) fn prune(secrets: &Path, now: DateTimeUtc) -> io::Result<()> {
    let now = Duration::from_millis(now.millis().try_into().unwrap_or_default());
    let Some(oldest) = now
        .checked_sub(MARKER_AGE)
        .map(|age| SystemTime::UNIX_EPOCH + age)
    else {
        return Ok(());
    };
    let mut failed = None;
    for entry in fs::read_dir(secrets)? {
        let entry = entry?;
        let name = entry.file_name();
        let is_marker = name
            .to_str()
            .is_some_and(|name| name.starts_with(MARKER_PREFIX) && name.ends_with(".bin"));
        if !is_marker {
            continue;
        }
        let pruned = entry.metadata().and_then(|found| {
            if found.modified()? < oldest {
                fs::remove_file(entry.path())?;
            }
            Ok(())
        });
        match pruned {
            Err(error) if error.kind() != ErrorKind::NotFound => failed = Some(error),
            _ => {}
        }
    }
    failed.map_or(Ok(()), Err)
}

/// The one proof a request may be looked at with more than once.
#[derive(Clone, Default)]
pub(crate) struct Looks(Arc<OnceLock<String>>);

impl Looks {
    /// Whether this request used `proof` itself.
    pub(crate) fn used(&self, proof: &Proof) -> bool {
        self.0.get() == Some(&proof.marker())
    }

    pub(crate) fn note(&self, proof: &Proof) {
        let _ = self.0.set(proof.marker());
    }
}

/// For a gate that asks for a session before a route that asks again: the
/// checks of one request then share its proof, which would else be taken for a
/// replay. Call it before a check that is not the last, with the request's own
/// extensions; a second gate leaves what the first one noted.
pub fn checked_twice(extensions: &mut Extensions) {
    extensions.get_or_insert_default::<Looks>();
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use super::*;

    #[test]
    fn only_old_markers_are_removed() {
        let secrets = tempfile::tempdir().unwrap();
        let now = DateTimeUtc::from_millis(1_767_323_045_678).unwrap();
        let written = |name: &str, age: Duration| {
            let path = secrets.path().join(name);
            let file = File::create(&path).unwrap();
            let at = Duration::from_millis(1_767_323_045_678) - age;
            file.set_modified(SystemTime::UNIX_EPOCH + at).unwrap();
            path
        };
        let day = Duration::from_hours(24);
        let old = written("dpop-proof-old.bin", day + Duration::from_secs(1));
        let kept = [
            written("dpop-proof-fresh.bin", day - Duration::from_secs(1)),
            written("server-signing-key.bin", day * 40),
            written("dpop-proof-old.bin.7a11a000.tmp", day * 40),
        ];
        prune(secrets.path(), now).unwrap();
        assert!(!old.exists());
        assert!(kept.iter().all(|path| path.exists()));
    }
}
