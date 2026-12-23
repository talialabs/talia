//! How the window of a desktop app gets in (`--mode desktop`): with what the
//! app handed this server when it started it. Upstream: `PairingGrantStore.ts`,
//! `shared/desktopBootstrapToken.ts`, `shared/desktopReadinessProof.ts`.

use hmac::{Hmac, KeyInit as _, Mac as _};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;
use talia_app::Desktop;

/// The subject of the sessions it gets.
pub(crate) const SUBJECT: &str = "desktop-bootstrap";

/// How long a credential that was only handed over once stays good.
const SEED_MILLIS: i64 = 24 * 60 * 60 * 1000;
/// A derived one changes this often; the one before and the next are good too,
/// for a clock that lags (WSL).
const WINDOW_MILLIS: i64 = 12 * 60 * 60 * 1000;

fn mac(secret: &str, message: &str) -> Option<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).ok()?;
    mac.update(message.as_bytes());
    let bytes = mac.finalize().into_bytes();
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn same(one: &str, other: &str) -> bool {
    one.as_bytes().ct_eq(other.as_bytes()).into()
}

/// Whether `credential` is the app's. It can be spent again and again: the app
/// signs in anew after a reload, or when its session has ended. `started` is
/// when this server started.
pub(crate) fn admits(desktop: &Desktop, credential: &str, started: i64, now: i64) -> bool {
    // An empty secret or credential would let in whoever knows how talia works.
    let held = |secret: &Option<String>| secret.clone().filter(|held| !held.is_empty());
    match held(&desktop.secret) {
        Some(secret) => {
            let window = now.div_euclid(WINDOW_MILLIS);
            [window - 1, window, window + 1]
                .into_iter()
                .filter_map(|window| mac(&secret, &format!("t3-desktop-bootstrap:{window}")))
                .any(|token| same(&token, credential))
        }
        None => held(&desktop.token)
            .is_some_and(|token| now < started + SEED_MILLIS && same(&token, credential)),
    }
}

/// The answer to `challenge`, which shows the app that it speaks to the server
/// it started and not to another listener at the same address.
pub(crate) fn readiness_proof(desktop: &Desktop, challenge: &str) -> Option<String> {
    let secret = desktop.readiness_secret.as_deref();
    let secret = secret.filter(|secret| !secret.is_empty())?;
    // As upstream counts it, in UTF-16 units.
    let length = challenge.encode_utf16().count();
    (1..=128)
        .contains(&length)
        .then(|| mac(secret, &format!("t3-desktop-readiness:{challenge}")))
        .flatten()
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Recorded {
        bootstrap_tokens: Vec<Token>,
        readiness_proofs: Vec<Proof>,
    }

    #[derive(Deserialize)]
    struct Token {
        now: i64,
        token: String,
    }

    #[derive(Deserialize)]
    struct Proof {
        challenge: String,
        proof: String,
    }

    fn recorded() -> Recorded {
        serde_json::from_str(include_str!("../tests/upstream/expected/functions.json")).unwrap()
    }

    fn rotating() -> Desktop {
        Desktop {
            token: Some("seed".to_owned()),
            secret: Some("a desktop secret".to_owned()),
            readiness_secret: Some("a readiness secret".to_owned()),
        }
    }

    #[test]
    fn a_derived_credential_is_good_in_the_windows_upstream_takes() {
        let desktop = rotating();
        for Token { now, token } in recorded().bootstrap_tokens {
            for late in [-WINDOW_MILLIS, 0, WINDOW_MILLIS] {
                assert!(admits(&desktop, &token, 0, now + late), "{now} {late}");
            }
            for late in [-2 * WINDOW_MILLIS, 2 * WINDOW_MILLIS] {
                assert!(!admits(&desktop, &token, 0, now + late), "{now} {late}");
            }
        }
        // With a secret, the credential handed over says nothing.
        assert!(!admits(&desktop, "seed", 0, 0));
    }

    #[test]
    fn a_credential_handed_over_is_good_for_a_day() {
        let desktop = Desktop {
            token: Some("seed".to_owned()),
            ..Desktop::default()
        };
        assert!(admits(&desktop, "seed", 1000, 1000));
        assert!(admits(&desktop, "seed", 1000, 999 + SEED_MILLIS));
        assert!(!admits(&desktop, "seed", 1000, 1000 + SEED_MILLIS));
        for wrong in ["", "see", "seed ", "SEED"] {
            assert!(!admits(&desktop, wrong, 1000, 1000), "{wrong:?}");
        }
    }

    #[test]
    fn nothing_and_an_empty_secret_let_nobody_in() {
        let empty = Some(String::new());
        for desktop in [
            Desktop::default(),
            Desktop {
                token: empty.clone(),
                secret: empty.clone(),
                readiness_secret: empty,
            },
        ] {
            let derived = mac("", "t3-desktop-bootstrap:0").unwrap();
            assert!(!admits(&desktop, "", 0, 0));
            assert!(!admits(&desktop, &derived, 0, 0));
            assert_eq!(readiness_proof(&desktop, "x"), None);
        }
    }

    #[test]
    fn readiness_is_proved_as_upstream_does() {
        let desktop = rotating();
        for Proof { challenge, proof } in recorded().readiness_proofs {
            assert_eq!(readiness_proof(&desktop, &challenge), Some(proof));
        }
        assert_eq!(readiness_proof(&desktop, ""), None);
        assert!(readiness_proof(&desktop, &"x".repeat(128)).is_some());
        assert_eq!(readiness_proof(&desktop, &"x".repeat(129)), None);
    }
}
