//! Saving a provider's key on the server, and removing it (`setCloudSpeechKey`). The server keeps
//! it and never gives it out again; this app only carries what was typed to it.

use std::fmt;

use hyper::Method;
use serde_json::json;

use super::desk::{Missed, PATIENCE, Wires};
use super::{Heard, NO_ANSWER, Provider};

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

const NOT_SAVED: &str = "Couldn’t save this change. Check your connection and try again.";

/// Saves the key, or with none removes it. Sent once: it is not sent again by itself.
pub(super) async fn set(wires: Wires, number: u64, provider: Provider, key: Option<ApiKey>) {
    let body = json!({ "key": key.map(|key| key.0) });
    let path = format!("/api/voice/cloud/{}/key", provider.id());
    let answer = wires.post_json(Method::POST, &path, &body, PATIENCE).await;
    let done = match answer {
        // It never left: nothing was changed.
        Err(Missed::NotSent(why)) => Err(why),
        Err(Missed::Lost) => Err(NO_ANSWER.to_owned()),
        Ok((false, _)) => Err(NOT_SAVED.to_owned()),
        Ok((true, _)) => Ok(()),
    };
    wires.tell(number, Heard::Keyed(done));
}

#[cfg(test)]
mod tests {
    use super::*;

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
