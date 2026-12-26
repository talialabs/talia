//! Why something of Talia Connect did not work, in people's words. Upstream:
//! `client-runtime/src/relay/errorPresentation.ts`, `client-runtime/src/connection/errors.ts` and
//! `apps/web/src/cloud/relayFailureReason.ts`; what they say is in
//! `tests/upstream/expected/connect.json`. Nothing that was sent is ever in one of these.

use serde::Deserialize;

const NETWORK: &str = "Your DNS or firewall may be blocking Talia Connect. Try another network, such as a different Wi-Fi or mobile data.";

/// Said when the machine takes the address it was asked at for another one.
const OTHER_ADDRESS: &str = "The server was asked at this address and saw another one. If a proxy is in front of it, the proxy must pass on the Host header and say with X-Forwarded-Proto whether it was asked over https.";

/// What to do about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// It may work later.
    Later,
    /// It fails again until a person does something.
    Blocked,
    /// The machine is not in the account (any more). It is linked again on that machine.
    Unlinked,
    /// The machine asks its owner about this device first.
    Unapproved,
    /// The sign-in is over.
    SignedOut,
    /// The machine does not take what it gave when an address of it was paired directly.
    NotTaken,
}

/// A failure in people's words.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{words}")]
pub struct Refusal {
    pub(crate) words: String,
    /// One short line for a notice.
    short: Option<&'static str>,
    pub(crate) kind: Kind,
    /// What the service calls this request.
    trace: Option<String>,
    /// The service, or the machine, does not take the token that was sent.
    pub(super) bad_token: bool,
    /// The account has this many machines, and may have no more.
    pub(super) full: Option<u32>,
}

impl Refusal {
    pub(super) fn new(kind: Kind, words: impl Into<String>) -> Self {
        Self {
            words: words.into(),
            short: None,
            kind,
            trace: None,
            bad_token: false,
            full: None,
        }
    }

    pub(super) fn signed_out() -> Self {
        Self::new(
            Kind::SignedOut,
            "Your Talia Connect sign-in changed. Sign in again to connect to this machine.",
        )
    }

    /// The service was not reached. What the system said of it names no secret, but nothing a
    /// person can use either.
    #[must_use]
    pub fn unreachable() -> Self {
        Self {
            short: Some("Could not reach Talia Connect. Check your network."),
            ..Self::new(
                Kind::Later,
                format!("Could not reach Talia Connect. {NETWORK}"),
            )
        }
    }

    pub(super) fn silent() -> Self {
        Self {
            short: Some("Talia Connect timed out. Try again."),
            ..Self::new(Kind::Later, "Talia Connect did not answer in time.")
        }
    }

    pub(super) fn unreadable() -> Self {
        Self::new(
            Kind::Later,
            "Talia Connect gave an answer that talia cannot read.",
        )
    }

    /// The machine's address was not reached although the service knows it.
    pub(super) fn machine_away(why: &str) -> Self {
        Self::new(Kind::Later, format!("{why} {NETWORK}"))
    }

    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// One line for a notice.
    #[must_use]
    pub fn short(&self) -> &str {
        self.short.unwrap_or(&self.words)
    }

    #[must_use]
    pub fn trace(&self) -> Option<&str> {
        self.trace.as_deref()
    }

    /// What the service said no with.
    pub(super) fn of_service(status: u16, body: &[u8]) -> Self {
        if let Some(said) = Said::read(body)
            && let Some((kind, words)) = said.of_service()
        {
            return Self {
                short: (said.tag == "RelayInternalError")
                    .then_some("Talia Connect is unavailable. Try again."),
                bad_token: said.tag == "RelayAuthInvalidError"
                    && said.reason.as_deref() == Some("invalid_bearer"),
                full: said.full(),
                trace: said.trace_id,
                ..Self::new(kind, words)
            };
        }
        let words = if status == 504 {
            "Relay timed out before it finished the request (HTTP 504). Try again in a few minutes. If it keeps failing, copy the trace ID when you report it.".to_owned()
        } else {
            format!("Relay returned an unexpected HTTP {status}.")
        };
        Self {
            short: match status {
                504 => Some("Talia Connect timed out. Try again."),
                500.. => Some("Talia Connect is unavailable. Try again."),
                _ => None,
            },
            ..Self::new(Kind::Later, words)
        }
    }

    /// What a machine said no with, when this device asked it for a session.
    pub(crate) fn of_machine(status: u16, body: &[u8]) -> Self {
        if let Some(said) = Said::read(body)
            && let Some((kind, words)) = said.of_machine()
        {
            return Self {
                // Where it is the proof, the token may be good.
                bad_token: said.tag == "EnvironmentAuthInvalidError"
                    && said.reason.as_deref() != Some("missing_credential")
                    && said.dpop_failure_reason.is_none(),
                trace: said.trace_id,
                ..Self::new(kind, words)
            };
        }
        Self::new(Kind::Later, format!("The machine answered with {status}."))
    }

    /// [`Refusal::of_machine`] at an address that the person gave, where a proxy may be in front of
    /// the machine. The proof is for the address, which the machine then has to know.
    pub(super) fn of_address(status: u16, body: &[u8]) -> Self {
        let refusal = Self::of_machine(status, body);
        let why = Said::read(body).and_then(|said| said.dpop_failure_reason);
        if why.as_deref() != Some("request_mismatch") {
            return refusal;
        }
        Self {
            words: OTHER_ADDRESS.to_owned(),
            ..refusal
        }
    }

    /// The person compares the code with the one the machine shows.
    pub(super) fn unapproved(host: &str, code: &str) -> Self {
        Self::new(
            Kind::Unapproved,
            format!("Approve this device on {host}. It shows code {code}."),
        )
    }
}

/// An error as the service and the machines write one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    #[serde(rename = "_tag")]
    tag: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    dpop_failure_reason: Option<String>,
    #[serde(default)]
    credential_failure_reason: Option<String>,
    #[serde(default)]
    trace_id: Option<String>,
    /// How far the service came with a tunnel.
    #[serde(default)]
    provisioning_stage: Option<String>,
    #[serde(default)]
    max_tunnels: Option<f64>,
}

impl Said {
    fn read(body: &[u8]) -> Option<Self> {
        let mut said: Self = serde_json::from_slice(body).ok()?;
        // These are shown: words of the protocol, not whatever a page in between says.
        let is_word = |word: &String| {
            let mut letters = word.bytes();
            word.len() <= 64
                && letters.all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
        };
        said.trace_id = said.trace_id.filter(is_word);
        said.provisioning_stage = said.provisioning_stage.filter(is_word);
        said.reason.as_ref().is_none_or(is_word).then_some(said)
    }

    /// Clocks that differ are the usual cause (`dpopFailureHint`).
    fn unproven(&self, words: &str) -> String {
        let hint = match self.dpop_failure_reason.as_deref() {
            Some("time_window") => {
                "Hint: Check that automatic date and time is enabled on both devices, then try again."
            }
            None => {
                "Hint: Try again. If it still fails, clock skew may be the cause; check that automatic date and time is enabled on both devices."
            }
            Some(_) => "Hint: Try again. If the problem continues, copy the trace ID.",
        };
        format!("{words} {hint}")
    }

    /// How many machines the account may have, when it has them.
    fn full(&self) -> Option<u32> {
        let most = self
            .max_tunnels
            .filter(|most| (0.0..1000.0).contains(most))?;
        let is_limit = self.tag == "RelayEnvironmentLinkLimitExceededError";
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it is a small number"
        )]
        is_limit.then_some(most as u32)
    }

    /// What the service says to a link.
    fn of_link(&self) -> Option<(Kind, String)> {
        let reason = self.reason.as_deref();
        Some(match (self.tag.as_str(), reason) {
            ("RelayEnvironmentLinkProofExpiredError", _) => (
                Kind::Later,
                "Relay rejected an expired environment link proof.".to_owned(),
            ),
            ("RelayEnvironmentLinkProofInvalidError", Some(reason)) => (
                Kind::Blocked,
                format!("Relay rejected the environment link proof ({reason})."),
            ),
            ("RelayEnvironmentLinkFailedError", Some(reason)) => (
                Kind::Later,
                format!("Relay could not link the environment ({reason})."),
            ),
            ("RelayEnvironmentLinkUnavailableError", Some(reason)) => {
                let stage = self.provisioning_stage.as_ref();
                let stage = stage.map(|stage| format!(" Failed stage: {stage}."));
                let words = format!(
                    "Relay cannot provision the managed endpoint ({reason}).{}",
                    stage.unwrap_or_default()
                );
                (Kind::Later, words)
            }
            // Upstream also says how to buy more, which talia's service does not have.
            ("RelayEnvironmentLinkLimitExceededError", _) => {
                let most = self.full()?;
                let words = format!(
                    "Relay refused the link: this account already has its maximum of {most} managed tunnels. Unlink an environment to free one up."
                );
                (Kind::Blocked, words)
            }
            _ => return None,
        })
    }

    /// What the service says of a machine that asks to join the account.
    fn of_request(&self) -> Option<(Kind, String)> {
        let words = match (self.tag.as_str(), self.reason.as_deref()) {
            ("RelayHostRequestInvalidError", Some("key_mismatch")) => {
                "This machine's key changed. Refresh and compare the code again.".to_owned()
            }
            ("RelayHostRequestInvalidError", Some(reason)) => {
                format!("Relay rejected the machine request ({reason}).")
            }
            ("RelayHostRequestNotFoundError", _) => {
                "This machine request no longer exists.".to_owned()
            }
            ("RelayHostRequestConflictError", _) => {
                "This machine request was already handled.".to_owned()
            }
            ("RelayHostRequestRateLimitedError", _) => {
                "Too many machines are waiting for this address.".to_owned()
            }
            _ => return None,
        };
        Some((Kind::Blocked, words))
    }

    fn of_service(&self) -> Option<(Kind, String)> {
        let reason = self.reason.as_deref();
        Some(match (self.tag.as_str(), reason) {
            ("RelayAuthInvalidError", Some("missing_bearer" | "invalid_bearer")) => (
                Kind::Blocked,
                "Relay rejected the cloud session token.".to_owned(),
            ),
            ("RelayAuthInvalidError", Some("invalid_dpop")) => (
                Kind::Blocked,
                self.unproven("Relay rejected the DPoP proof."),
            ),
            ("RelayAuthInvalidError", _) => (
                Kind::Blocked,
                "Relay rejected the authenticated request.".to_owned(),
            ),
            ("RelayEnvironmentConnectNotAuthorizedError", reason) => match reason {
                Some("environment_link_not_found") => (
                    Kind::Unlinked,
                    "Relay has no active link for this environment. If it was deregistered from Talia Connect, link it again on that machine.".to_owned(),
                ),
                Some("managed_endpoint_allocation_not_ready") => (
                    Kind::Later,
                    "The environment's Talia Connect tunnel is still being set up.".to_owned(),
                ),
                Some("endpoint_provider_not_managed") => (
                    Kind::Blocked,
                    "This environment is linked only to publish agent activity, so it cannot accept connections. On that computer, open Settings > Sharing & access and turn Talia Connect on.".to_owned(),
                ),
                Some(reason) => (
                    Kind::Blocked,
                    format!("Relay rejected the environment connection request ({reason})."),
                ),
                None => (
                    Kind::Blocked,
                    "Relay rejected the environment connection request.".to_owned(),
                ),
            },
            ("RelayEnvironmentEndpointUnavailableError", Some(reason)) => (
                Kind::Later,
                format!("Relay could not reach the environment endpoint ({reason})."),
            ),
            ("RelayEnvironmentEndpointTimedOutError", _) => (
                Kind::Later,
                "Relay timed out while contacting the environment endpoint.".to_owned(),
            ),
            ("RelayInternalError", Some(reason)) => (
                Kind::Later,
                format!("Relay encountered an internal error ({reason})."),
            ),
            _ => return self.of_link().or_else(|| self.of_request()),
        })
    }

    fn of_machine(&self) -> Option<(Kind, String)> {
        let (kind, words) = match (self.tag.as_str(), self.reason.as_deref()) {
            ("EnvironmentAuthInvalidError", Some("missing_credential")) => (
                Kind::Blocked,
                "The environment did not receive credentials for this request.",
            ),
            ("EnvironmentAuthInvalidError", _) => match self.credential_failure_reason.as_deref() {
                Some("session_expired") => (Kind::Blocked, "The environment session has expired."),
                Some("session_revoked") => (Kind::Blocked, "The environment session was revoked."),
                _ => {
                    let words = self.unproven("The environment credential is invalid.");
                    return Some((Kind::Blocked, words));
                }
            },
            ("EnvironmentScopeRequiredError" | "EnvironmentOperationForbiddenError", _) => (
                Kind::Blocked,
                "The environment credential does not grant the required access.",
            ),
            ("EnvironmentRequestInvalidError", _) => (
                Kind::Blocked,
                "The environment rejected the authentication request.",
            ),
            ("EnvironmentResourceNotFoundError", _) => (
                Kind::Blocked,
                "The environment endpoint could not be found.",
            ),
            ("EnvironmentConnectApprovalPendingError", _) => (
                Kind::Unapproved,
                "This device is waiting for approval on the host.",
            ),
            ("EnvironmentInternalError", _) => (
                Kind::Later,
                "The environment could not authorize the connection.",
            ),
            _ => return None,
        };
        Some((kind, words.to_owned()))
    }
}

/// Why a machine is away, when the service knows (`relayOfflineReasonMessage`).
pub(super) fn offline(reason: &str) -> Option<&'static str> {
    (reason == "tunnel_released").then_some(
        "Offline for a while, so its Talia Connect tunnel was removed. Start talia on that computer and update it to the latest version to reconnect.",
    )
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// Upstream's words with this product's name.
    fn named(words: &Value) -> String {
        let words = words.as_str().expect("words");
        words
            .replace("T3 Connect", "Talia Connect")
            .replace("T3 Code", "talia")
    }

    fn looks(made: &Value, refusal: &Refusal) {
        assert_eq!(refusal.words, named(&made["words"]), "{made}");
        let blocked = matches!(refusal.kind, Kind::Blocked | Kind::Unlinked);
        assert_eq!(Some(blocked), made["blocked"].as_bool(), "{made}");
    }

    #[test]
    fn it_says_what_upstream_says() {
        let upstream = include_str!("../../tests/upstream/expected/connect.json");
        let upstream: Value = serde_json::from_str(upstream).expect("upstream's answers");
        let list = |name: &str| upstream[name].as_array().expect("a list").clone();
        for made in list("refusals") {
            let status = u16::try_from(made["status"].as_u64().expect("a status"));
            let body = talia_json::stringify(&made["body"]);
            let refusal = Refusal::of_service(status.expect("a status"), body.as_bytes());
            looks(&made, &refusal);
            assert_eq!(refusal.trace(), Some("trace-1"));
        }
        for made in list("links") {
            let status = u16::try_from(made["status"].as_u64().expect("a status"));
            let body = talia_json::stringify(&made["body"]);
            let refusal = Refusal::of_service(status.expect("a status"), body.as_bytes());
            assert_eq!(refusal.words, named(&made["words"]), "{made}");
            assert_eq!(refusal.trace(), Some("trace-1"));
        }
        for made in list("statuses") {
            let status = u16::try_from(made["status"].as_u64().expect("a status"));
            let refusal = Refusal::of_service(status.expect("a status"), b"<html>");
            assert_eq!(refusal.words, named(&made["words"]));
        }
        for made in list("machines") {
            let body = talia_json::stringify(&made["body"]);
            looks(&made, &Refusal::of_machine(400, body.as_bytes()));
        }
        assert_eq!(
            offline("tunnel_released").map(str::to_owned),
            Some(named(&upstream["offline"]))
        );
    }

    #[test]
    fn what_is_no_word_of_the_protocol_is_not_shown() {
        let body = json!({"_tag": "RelayInternalError", "reason": "<b>Call this number</b>"});
        let refusal = Refusal::of_service(500, talia_json::stringify(&body).as_bytes());
        assert_eq!(refusal.words, "Relay returned an unexpected HTTP 500.");
        assert_eq!(refusal.short(), "Talia Connect is unavailable. Try again.");
    }
}
