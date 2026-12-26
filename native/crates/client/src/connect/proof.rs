//! The app's own key, and the proofs it signs (DPoP, RFC 9449). A token bound to the key is of no
//! use to whoever has only the token. Upstream: `client-runtime/src/relay/dpopProof.ts`; its own
//! output is in `tests/upstream/expected/connect.json`.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use url::Url;

/// The key cannot be made, read or used. It says nothing of the key itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("This device's key for Talia Connect cannot be used.")]
pub struct BadKey;

pub(crate) struct Key {
    pair: EcdsaKeyPair,
    /// Its public half, as numbers in base64url.
    x: String,
    y: String,
    thumbprint: String,
}

/// Only its public name.
impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Key").field(&self.thumbprint).finish()
    }
}

fn hashed(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(text))
}

impl Key {
    /// A new key as it is kept (PKCS #8).
    pub(crate) fn make() -> Result<Vec<u8>, BadKey> {
        let made =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new());
        Ok(made.map_err(|_| BadKey)?.as_ref().to_vec())
    }

    pub(crate) fn read(kept: &[u8]) -> Result<Self, BadKey> {
        let algorithm = &ECDSA_P256_SHA256_FIXED_SIGNING;
        let pair = EcdsaKeyPair::from_pkcs8(algorithm, kept, &SystemRandom::new());
        let pair = pair.map_err(|_| BadKey)?;
        // 4, then the two numbers of 32 bytes each.
        let point = pair.public_key().as_ref();
        let [4, numbers @ ..] = point else {
            return Err(BadKey);
        };
        let (x, y) = numbers.split_at_checked(32).ok_or(BadKey)?;
        let (x, y) = (URL_SAFE_NO_PAD.encode(x), URL_SAFE_NO_PAD.encode(y));
        // RFC 7638: these members in this order.
        let named = json!({ "crv": "P-256", "kty": "EC", "x": x, "y": y });
        let thumbprint = hashed(&talia_json::stringify(&named));
        Ok(Self {
            pair,
            x,
            y,
            thumbprint,
        })
    }

    /// The key's name, which is no secret.
    pub(crate) fn thumbprint(&self) -> &str {
        &self.thumbprint
    }

    /// Says that whoever sends this request has the key. Good once and for a few minutes, for this
    /// method and address, and with `token` only for that one.
    pub(crate) fn prove(
        &self,
        method: &str,
        address: &str,
        token: Option<&str>,
        once: &Once,
    ) -> Result<String, BadKey> {
        let signed = self.unsigned(method, address, token, once)?;
        let signature = self.pair.sign(&SystemRandom::new(), signed.as_bytes());
        let signature = signature.map_err(|_| BadKey)?;
        Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }

    fn unsigned(
        &self,
        method: &str,
        address: &str,
        token: Option<&str>,
        once: &Once,
    ) -> Result<String, BadKey> {
        let mut address = Url::parse(address).map_err(|_| BadKey)?;
        address.set_query(None);
        address.set_fragment(None);
        let jwk = json!({ "kty": "EC", "crv": "P-256", "x": self.x, "y": self.y });
        let header = json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": jwk });
        let mut says = json!({
            "htm": method.to_uppercase(),
            "htu": address.as_str(),
            "jti": once.id,
            "iat": once.now.div_euclid(1000),
        });
        if let Some(token) = token {
            says["ath"] = hashed(token).into();
        }
        let part = |value: &Value| URL_SAFE_NO_PAD.encode(talia_json::stringify(value));
        Ok(format!("{}.{}", part(&header), part(&says)))
    }
}

/// What makes a proof good only once: an id of its own, and when it was made.
pub(crate) struct Once {
    pub(crate) id: String,
    pub(crate) now: crate::time::Millis,
}

/// What the machine shows for this device while it waits to be approved, so that a person can
/// compare (`connectDeviceVerificationCode`).
pub(crate) fn device_code(thumbprint: &str) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    const SHOWN: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    let shown = thumbprint.bytes().take(8).map(|letter| {
        let value = LETTERS.iter().position(|known| *known == letter);
        char::from(SHOWN[value.unwrap_or(0) % SHOWN.len()])
    });
    let mut code: String = shown.collect();
    code.insert(code.len().min(4), '-');
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

    fn text(value: &Value) -> &str {
        value.as_str().expect("text")
    }

    fn upstream() -> Value {
        let made = include_str!("../../tests/upstream/expected/connect.json");
        serde_json::from_str(made).expect("upstream's answers")
    }

    #[test]
    fn a_proof_is_the_one_upstream_makes() {
        let upstream = upstream();
        let kept = URL_SAFE_NO_PAD.decode(text(&upstream["pkcs8"]));
        let key = Key::read(&kept.expect("a key")).expect("a key");
        assert_eq!(key.thumbprint(), text(&upstream["thumbprint"]));
        let public = UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key.pair.public_key());
        let proofs = upstream["proofs"].as_array().expect("proofs");
        assert!(proofs.len() > 4);
        for made in proofs {
            let once = Once {
                id: text(&made["jti"]).to_owned(),
                now: made["now"].as_i64().expect("a time"),
            };
            let (method, address) = (text(&made["method"]), text(&made["url"]));
            let token = made["accessToken"].as_str();
            let ours = key.prove(method, address, token, &once).expect("a proof");
            let theirs = text(&made["proof"]);
            // A signature is another one each time: the rest is the same, and both are good.
            let split = |proof: &str| {
                let (signed, signature) = proof.rsplit_once('.').expect("a signature");
                let signature = URL_SAFE_NO_PAD.decode(signature).expect("base64url");
                (signed.to_owned(), signature)
            };
            let ((ours, our_signature), (theirs, their_signature)) = (split(&ours), split(theirs));
            assert_eq!(ours, theirs, "{method} {address}");
            for signature in [our_signature, their_signature] {
                assert_eq!(public.verify(ours.as_bytes(), &signature), Ok(()));
            }
        }
    }

    #[test]
    fn the_code_of_a_device_is_the_one_the_machine_shows() {
        let upstream = upstream();
        let codes = upstream["codes"].as_array().expect("codes");
        assert!(codes.len() > 4);
        for made in codes {
            let thumbprint = text(&made["thumbprint"]);
            assert_eq!(device_code(thumbprint), text(&made["code"]), "{thumbprint}");
        }
    }

    #[test]
    fn a_new_key_is_another_one_and_says_nothing_of_itself() {
        let (one, other) = (Key::make().expect("a key"), Key::make().expect("a key"));
        let (first, second) = (Key::read(&one).expect("it"), Key::read(&other).expect("it"));
        assert_ne!(first.thumbprint(), second.thumbprint());
        let again = Key::read(&one).expect("the same");
        assert_eq!(first.thumbprint(), again.thumbprint());
        let shown = format!("{first:?}");
        assert_eq!(shown, format!("Key(\"{}\")", first.thumbprint()));
        assert_eq!(Key::read(&one[1..]).err(), Some(BadKey));
    }
}
