//! Linking this server with another machine, and forgetting one (`peerLinks.link`,
//! `peerLinks.unlink`; the web app's `LinkedEnvironmentsSettings.tsx`).

use std::time::Duration;

use serde_json::{Value, json};
use url::Url;

use crate::Call;

/// The other machine is reached before the answer.
const LINKING: Duration = Duration::from_secs(2 * 60);

/// What agents here may do on a linked machine: the value, its name, and what it means
/// (`AuthMcpClientAccess`, `accessConfig`).
pub const ACCESS: [(&str, &str, &str); 5] = [
    (
        "read-only",
        "Read only",
        "Read projects and threads. Cannot start, message or change anything.",
    ),
    (
        "approval-required",
        "Supervised",
        "Ask before commands and file changes.",
    ),
    (
        "auto-accept-edits",
        "Auto-accept edits",
        "Auto-approve edits, ask before other actions.",
    ),
    (
        "auto",
        "Auto",
        "Supported providers approve routine actions; others still ask.",
    ),
    (
        "full-access",
        "Full access",
        "Allow commands and edits without prompts.",
    ),
];

/// What holds whatever is picked (`LinkAccessPicker`).
pub const ACCESS_LIMIT: &str = "An agent never gets more access there than its own mode here. \
     Below full access, it can change only threads this link started, not that machine's own \
     threads, projects or settings.";

/// What a new link may do unless the user picks another.
pub const DEFAULT_ACCESS: &str = "approval-required";

/// Links the machine at `address`, with a pairing code made there. Sent once: the code is used up.
/// `expected` is the id and the name of the machine that must answer there, where one was named.
#[must_use]
pub fn link(address: &str, code: &str, access: &str, expected: Option<(&str, &str)>) -> Call {
    let mut payload = json!({"url": address.trim(), "pairingCode": code.trim(), "access": access});
    if let Some((environment_id, label)) = expected {
        payload["expectedEnvironmentId"] = json!(environment_id);
        payload["expectedLabel"] = json!(label);
    }
    Call::change("peerLinks.link", payload)
        .within(LINKING)
        .private()
}

#[must_use]
pub fn unlink(environment_id: &str) -> Call {
    let payload = json!({"environmentId": environment_id});
    Call::change("peerLinks.unlink", payload).within(LINKING)
}

/// Where a link to `address` sends its pairing code, which a username or path in it can hide
/// (`linkDestination`).
#[must_use]
pub fn destination(address: &str) -> String {
    let address = address.trim();
    match Url::parse(address) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => url.origin().ascii_serialization(),
        _ => address.to_owned(),
    }
}

/// Of [`unlink`]'s answer: the link is gone here and the session over there was not ended.
#[must_use]
pub fn left_there(answer: &Value) -> bool {
    answer["removed"] == true && answer["endedThere"] != true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_code_is_never_written_out() {
        let call = link(
            " https://tower.example.test ",
            " SECRET-CODE ",
            DEFAULT_ACCESS,
            None,
        );
        assert_eq!(call.payload["pairingCode"], "SECRET-CODE");
        assert!(call.payload.get("expectedEnvironmentId").is_none());
        assert_eq!(call.payload["url"], "https://tower.example.test");
        assert!(!call.asks_again());
        let written = format!("{call:?}");
        assert!(!written.contains("SECRET-CODE"), "{written}");
        assert!(written.contains("[private]"), "{written}");
    }

    #[test]
    fn the_destination_is_where_the_code_goes() {
        assert_eq!(
            destination("https://tower.example.test@Evil.example.test:443/x?y"),
            "https://evil.example.test"
        );
        assert_eq!(
            destination("http://192.0.2.7:3773/"),
            "http://192.0.2.7:3773"
        );
        assert_eq!(destination(" tower "), "tower");
    }
}
