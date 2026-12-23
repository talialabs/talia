//! Saving a provider's key on the server, and removing it (`setCloudSpeechKey`). The server keeps
//! it and never gives it out again; this app only carries what was typed to it.

use std::fmt;

use hyper::{Method, StatusCode};
use serde_json::json;

use super::desk::{Missed, PATIENCE, Wires};
use super::{Heard, Provider};

/// A provider's key as it was typed. It is not printed, whatever prints what holds it.
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// What the server takes for a key (`CloudSpeechApiKey`): up to 4096 printable characters
    /// without a blank, and no address.
    #[must_use]
    pub fn read(typed: &str) -> Option<Self> {
        let key = typed.trim();
        let printable = key.bytes().all(|byte| byte.is_ascii_graphic());
        if key.is_empty() || key.len() > 4096 || !printable || is_address(key) {
            return None;
        }
        Some(Self(key.to_owned()))
    }
}

/// `^[a-z][a-z\d+.-]*://`.
fn is_address(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once("://") else {
        return false;
    };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+.-".contains(&byte))
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ApiKey(…)")
    }
}

/// Why a key was not saved or removed, or is not known to have been. The server's own words are
/// not carried: they are not shown to anyone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyFailure {
    /// It never left: nothing was changed.
    NotSent,
    /// This session may not change it.
    NotAllowed,
    Refused,
    /// It left, and no answer came: it may have been done.
    Lost,
}

/// Saves the key, or with none removes it. Sent once: it is not sent again by itself.
pub(super) async fn set(wires: Wires, number: u64, provider: Provider, key: Option<ApiKey>) {
    let body = json!({ "key": key.map(|key| key.0) });
    let path = format!("/api/voice/cloud/{}/key", provider.id());
    let body = talia_json::stringify(&body).into_bytes();
    let answer = wires
        .send(Method::POST, &path, "application/json", body, PATIENCE)
        .await;
    wires.tell(
        number,
        Heard::Keyed(outcome(answer.map(|(status, _)| status))),
    );
}

/// What the answer, or the lack of one, says of the change.
fn outcome(answer: Result<StatusCode, Missed>) -> Result<(), KeyFailure> {
    match answer {
        Err(Missed::NotSent(_)) => Err(KeyFailure::NotSent),
        Err(Missed::Lost) => Err(KeyFailure::Lost),
        Ok(status) if status.is_success() => Ok(()),
        Ok(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => Err(KeyFailure::NotAllowed),
        Ok(_) => Err(KeyFailure::Refused),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_told_from_a_lost_answer() {
        let answered = |code| outcome(Ok(StatusCode::from_u16(code).expect("a status")));
        assert_eq!(answered(200), Ok(()));
        assert_eq!(answered(204), Ok(()));
        for code in [401, 403] {
            assert_eq!(answered(code), Err(KeyFailure::NotAllowed), "{code}");
        }
        for code in [400, 404, 409, 500, 503] {
            assert_eq!(answered(code), Err(KeyFailure::Refused), "{code}");
        }
        assert_eq!(outcome(Err(Missed::Lost)), Err(KeyFailure::Lost));
        let not_sent = Missed::NotSent("closed".to_owned());
        assert_eq!(outcome(Err(not_sent)), Err(KeyFailure::NotSent));
    }

    #[test]
    fn a_key_is_what_the_server_takes_and_is_never_printed() {
        let key = ApiKey::read("  sk-not-real_1:2  ").expect("a key");
        assert_eq!(key, ApiKey("sk-not-real_1:2".to_owned()));
        assert_eq!(format!("{key:?}"), "ApiKey(…)");
        for bad in [
            "",
            "  ",
            "two words",
            "https://example.test/k",
            "op://a/b",
            "né",
        ] {
            assert_eq!(ApiKey::read(bad), None, "{bad:?}");
        }
        assert!(ApiKey::read(&"k".repeat(4096)).is_some());
        assert!(ApiKey::read(&"k".repeat(4097)).is_none());
    }
}
