//! Why something of Talia Connect did not work, in people's words. Upstream:
//! `client-runtime/src/relay/errorPresentation.ts`, `client-runtime/src/connection/errors.ts` and
//! `apps/web/src/cloud/relayFailureReason.ts`; what they say is in
//! `tests/upstream/expected/connect.json`. Nothing that was sent is ever in one of these.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use crate::failure::{Cause, Class, Code, Failure, Hop, Stop, write_shown};
use crate::store::Store;
use crate::store::connect::Trouble;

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

/// Why the service lets this app in no more, although the token is good (`appSignIn`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shut {
    /// Somebody signed this app out from another device. Its key goes, and with it the servers that
    /// were paired by their address, also those outside the account.
    Ended,
    /// The account takes only apps that the person signed in by the browser since one was signed
    /// out, and this one has not shown that.
    Unconfirmed,
}

/// What came of a question to the service, as far as it says whether this device may go on without it
/// ([`super::outage`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Heard {
    /// Nothing, or that the service itself is broken. Whether that is so the machine finds out.
    Out,
    /// It does not let this device do what was asked, with the machine that was asked about.
    No,
    /// It lets this device do nothing at all.
    NoToAll,
}

impl Shut {
    pub(super) fn words(self) -> &'static str {
        match self {
            Self::Ended => {
                "Signed out from another device. Sign in again to use Talia Connect in this app. Servers you paired directly have to be paired again."
            }
            Self::Unconfirmed => {
                "Talia Connect needs a new sign-in from this app. If that does not help, update talia."
            }
        }
    }
}

/// A failure in people's words.
#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// The sign-in of this app is over at the service.
    pub(super) shut: Option<Shut>,
    /// None: it says nothing of that, as the answer of something in between.
    pub(super) heard: Option<Heard>,
    /// The Keychain did not give something, and may ask the person when it is asked again.
    pub(super) by_keychain: bool,
    /// Where it failed and why.
    stop: Stop,
    /// For whoever approves this device.
    code: Option<Code>,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write_shown(f, &self.words, self.code.as_ref())
    }
}

impl std::error::Error for Refusal {}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self {
            code: refusal.code,
            trace: refusal.trace,
            ..Self::new(refusal.words, refusal.stop)
        }
    }
}

impl Refusal {
    /// Something on this device, unless [`Refusal::at`] says where else.
    pub(super) fn new(kind: Kind, words: impl Into<String>) -> Self {
        Self {
            words: words.into(),
            short: None,
            kind,
            trace: None,
            bad_token: false,
            full: None,
            shut: None,
            heard: None,
            by_keychain: false,
            stop: Stop::at(Hop::Device),
            code: None,
        }
    }

    pub(super) fn at(self, stop: Stop) -> Self {
        Self { stop, ..self }
    }

    /// Something of `store` could not be read.
    pub(super) fn unread(store: &Store, error: &Trouble, words: String) -> Self {
        Self {
            by_keychain: store.asks() && matches!(error, Trouble::Io(_)),
            ..Self::new(Kind::Later, words)
        }
    }

    /// The service is out, as far as this device can see.
    pub(super) fn out(self) -> Self {
        Self {
            heard: Some(Heard::Out),
            ..self
        }
    }

    pub(super) fn signed_out() -> Self {
        Self::new(
            Kind::SignedOut,
            "Your Talia Connect sign-in changed. Sign in again to connect to this machine.",
        )
        .at(Stop::at(Hop::Device).class(Class::Authentication))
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
            .at(Stop::at(Hop::Service).class(Class::Unreachable))
            .out()
        }
    }

    pub(super) fn silent() -> Self {
        Self {
            short: Some("Talia Connect timed out. Try again."),
            ..Self::new(Kind::Later, "Talia Connect did not answer in time.")
                .at(Stop::at(Hop::Service).class(Class::Unreachable))
                .out()
        }
    }

    /// Neither the service nor the machine has a part in it.
    pub(super) fn by_a_proxy(why: String) -> Self {
        Self {
            short: Some("The proxy that is set on this device does not work."),
            ..Self::new(Kind::Later, why).at(Stop::by_a_proxy())
        }
    }

    pub(super) fn unreadable() -> Self {
        Self::new(
            Kind::Later,
            "Talia Connect gave an answer that talia cannot read.",
        )
        .at(Stop::at(Hop::Service))
    }

    /// The machine's address was not reached although the service knows it.
    pub(super) fn machine_away(why: &str) -> Self {
        Self::new(Kind::Later, format!("{why} {NETWORK}"))
            .at(Stop::at(Hop::Tunnel).class(Class::Unreachable))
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
            let shut = said.shut();
            return Self {
                short: (said.tag == "RelayInternalError")
                    .then_some("Talia Connect is unavailable. Try again."),
                shut,
                bad_token: shut.is_none()
                    && said.tag == "RelayAuthInvalidError"
                    && said.reason.as_deref() == Some("invalid_bearer"),
                full: said.full(),
                heard: said.heard(status),
                stop: said.stop_of_service(),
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
            // With a status the service was reached.
            stop: Stop::at(Hop::Service)
                .cause(Cause::ServiceError)
                .status(status),
            heard: (status >= 500).then_some(Heard::Out),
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
                stop: said.stop_of_machine(),
                trace: said.trace_id,
                ..Self::new(kind, words)
            };
        }
        // Not in talia's words: it may be something in front of the machine that says so.
        Self::new(Kind::Later, format!("The machine answered with {status}."))
            .at(Stop::default().status(status))
    }

    /// [`Refusal::of_machine`] at an address that the person gave, where a proxy may be in front of
    /// the machine. The proof is for the address, which the machine then has to know.
    pub(crate) fn of_address(status: u16, body: &[u8]) -> Self {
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

    /// The machine says that the session itself is over, and not only that this token is.
    pub(super) fn is_over(&self) -> bool {
        matches!(
            self.stop.cause,
            Some(Cause::SessionExpired | Cause::SessionRevoked)
        )
    }

    /// The same where pairing this device once more is what helps.
    pub(crate) fn into_sign_in(self) -> Failure {
        let mut failure = Failure::sign_in();
        if self.is_over() {
            failure.stop = self.stop;
        }
        failure.trace = self.trace;
        failure
    }

    /// The person compares the code with the one the machine shows.
    pub(super) fn unapproved(host: &str, code: &str) -> Self {
        Self {
            code: Some(Code::new(code)),
            stop: Stop::at(Hop::Machine).cause(Cause::ApprovalPending),
            ..Self::new(Kind::Unapproved, format!("Approve this device on {host}."))
        }
    }
}

/// What cannot be read as what it should be counts as not said: a newer service or machine may say
/// something else there, and the rest is good all the same.
fn if_known<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    said: D,
) -> Result<Option<T>, D::Error> {
    let said = serde_json::Value::deserialize(said)?;
    Ok(serde_json::from_value(said).ok())
}

/// An error as the service and the machines write one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    #[serde(rename = "_tag")]
    tag: String,
    #[serde(default, deserialize_with = "if_known")]
    reason: Option<String>,
    /// Talia's own: upstream's service does not say it.
    #[serde(default, deserialize_with = "if_known")]
    app_sign_in: Option<String>,
    #[serde(default, deserialize_with = "if_known")]
    dpop_failure_reason: Option<String>,
    #[serde(default, deserialize_with = "if_known")]
    credential_failure_reason: Option<String>,
    /// What the service met on its way to the machine.
    #[serde(default, deserialize_with = "if_known")]
    endpoint_failure: Option<String>,
    #[serde(default, deserialize_with = "if_known")]
    endpoint_status: Option<u16>,
    #[serde(default, deserialize_with = "if_known")]
    trace_id: Option<String>,
    /// How far the service came with a tunnel.
    #[serde(default, deserialize_with = "if_known")]
    provisioning_stage: Option<String>,
    #[serde(default, deserialize_with = "if_known")]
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

    fn shut(&self) -> Option<Shut> {
        match self.app_sign_in.as_deref()? {
            _ if self.tag != "RelayAuthInvalidError" => None,
            "ended" => Some(Shut::Ended),
            "unconfirmed" => Some(Shut::Unconfirmed),
            _ => None,
        }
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
        if let Some(shut) = self.shut() {
            return Some((Kind::SignedOut, shut.words().to_owned()));
        }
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

    /// What the service says of this device, or of itself.
    fn heard(&self, status: u16) -> Option<Heard> {
        match (self.tag.as_str(), self.reason.as_deref()) {
            ("RelayAuthInvalidError", _) => Some(Heard::NoToAll),
            // It waits for the machine.
            (
                "RelayEnvironmentConnectNotAuthorizedError",
                Some("managed_endpoint_allocation_not_ready"),
            ) => None,
            ("RelayEnvironmentConnectNotAuthorizedError", _) => Some(Heard::No),
            // So a service that was closed for good answers, with 503 (patch 7 of `connect/service`).
            ("RelayEnvironmentLinkUnavailableError", Some("managed_endpoint_not_configured")) => {
                Some(Heard::No)
            }
            ("RelayInternalError", _) => (status >= 500).then_some(Heard::Out),
            // The tunnel or the machine is away, or it was about a link: the service is there.
            _ => None,
        }
    }

    /// Where the service says that it failed (`relayProtectedError`).
    fn stop_of_service(&self) -> Stop {
        let (service, tunnel) = (Stop::at(Hop::Service), Stop::at(Hop::Tunnel));
        match (self.tag.as_str(), self.reason.as_deref()) {
            ("RelayAuthInvalidError", _) => service
                .class(Class::Authentication)
                .cause(self.proof_failure()),
            ("RelayEnvironmentLinkProofExpiredError", _) => service.class(Class::Authentication),
            (
                "RelayEnvironmentConnectNotAuthorizedError",
                Some("managed_endpoint_allocation_not_ready"),
            ) => tunnel.cause(Cause::TunnelPending),
            (
                "RelayEnvironmentConnectNotAuthorizedError",
                Some("endpoint_provider_not_managed"),
            ) => tunnel
                .class(Class::Permission)
                .cause(Cause::TunnelNotEnabled),
            ("RelayEnvironmentConnectNotAuthorizedError", Some("environment_link_not_found")) => {
                service.class(Class::Permission).cause(Cause::NotLinked)
            }
            ("RelayEnvironmentEndpointTimedOutError", _) => {
                tunnel.class(Class::Unreachable).cause(Cause::Timeout)
            }
            ("RelayEnvironmentEndpointUnavailableError", reason) => {
                let cause = match self.endpoint_failure.as_deref() {
                    Some(word) => Cause::of_endpoint(word),
                    None => (reason == Some("endpoint_response_invalid"))
                        .then_some(Cause::InvalidResponse),
                };
                // The tunnel carried the request when talia is what failed to answer.
                let stop = match cause {
                    Some(Cause::OriginUnreachable | Cause::InvalidResponse) => {
                        Stop::at(Hop::Machine)
                    }
                    _ => tunnel,
                };
                stop.cause(cause).status(self.endpoint_status)
            }
            ("RelayEnvironmentLinkUnavailableError", _) => tunnel,
            ("RelayEnvironmentLinkFailedError" | "RelayInternalError", _) => {
                service.cause(Cause::ServiceError)
            }
            _ => service.class(Class::Permission),
        }
    }

    /// Where a machine says that it failed (`mapRemoteEnvironmentError`).
    fn stop_of_machine(&self) -> Stop {
        let machine = Stop::at(Hop::Machine);
        match (self.tag.as_str(), self.reason.as_deref()) {
            ("EnvironmentAuthInvalidError", reason) => {
                let cause = match self.credential_failure_reason.as_deref() {
                    _ if reason == Some("missing_credential") => Some(Cause::MissingCredential),
                    Some("session_expired") => Some(Cause::SessionExpired),
                    Some("session_revoked") => Some(Cause::SessionRevoked),
                    _ => self.proof_failure(),
                };
                machine.class(Class::Authentication).cause(cause)
            }
            ("EnvironmentScopeRequiredError" | "EnvironmentOperationForbiddenError", _) => {
                machine.class(Class::Permission)
            }
            ("EnvironmentConnectApprovalPendingError", _) => machine.cause(Cause::ApprovalPending),
            ("EnvironmentInternalError", _) => machine.cause(Cause::ServerError),
            _ => machine,
        }
    }

    fn proof_failure(&self) -> Option<Cause> {
        { self.dpop_failure_reason.as_deref() }.and_then(Cause::of_proof)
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

    use super::super::web::NoAnswer;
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

    /// Whether this device may ask the machine to go on without the service, and what ends that.
    #[test]
    fn only_a_silent_or_broken_service_is_out() {
        let link = "RelayEnvironmentConnectNotAuthorizedError";
        let heard = |status: u16, tag: &str, reason: &str| {
            let body = json!({"_tag": tag, "reason": reason, "traceId": "t"});
            Refusal::of_service(status, talia_json::stringify(&body).as_bytes()).heard
        };
        for (status, tag, reason, expected) in [
            (
                401,
                "RelayAuthInvalidError",
                "invalid_bearer",
                Some(Heard::NoToAll),
            ),
            (403, link, "environment_link_not_found", Some(Heard::No)),
            (403, link, "managed_endpoint_allocation_not_ready", None),
            (500, "RelayInternalError", "x", Some(Heard::Out)),
            (400, "RelayInternalError", "x", None),
            (
                503,
                "RelayEnvironmentLinkUnavailableError",
                "managed_endpoint_not_configured",
                Some(Heard::No),
            ),
            (502, "RelayEnvironmentEndpointUnavailableError", "x", None),
        ] {
            assert_eq!(
                heard(status, tag, reason),
                expected,
                "{status} {tag} {reason}"
            );
        }
        for (status, expected) in [
            (302, None),
            (403, None),
            (404, None),
            (429, None),
            (500, Some(Heard::Out)),
            (503, Some(Heard::Out)),
        ] {
            assert_eq!(
                Refusal::of_service(status, b"<html>").heard,
                expected,
                "{status}"
            );
        }
        for silent in [NoAnswer::Silent, NoAnswer::Unreachable(String::new())] {
            assert_eq!(silent.of_service().heard, Some(Heard::Out));
        }
        assert_eq!(Refusal::unreadable().heard, None);
        assert_eq!(Refusal::signed_out().heard, None);
    }

    #[test]
    fn what_is_no_word_of_the_protocol_is_not_shown() {
        let body = json!({"_tag": "RelayInternalError", "reason": "<b>Call this number</b>"});
        let refusal = Refusal::of_service(500, talia_json::stringify(&body).as_bytes());
        assert_eq!(refusal.words, "Relay returned an unexpected HTTP 500.");
        assert_eq!(refusal.short(), "Talia Connect is unavailable. Try again.");
    }

    /// Upstream says of a service that answered with no cause that it cannot be reached.
    fn stops(made: &Value, failure: &Failure) {
        let ours = crate::offline::headline("Workshop", failure);
        let theirs = named(&made["headline"]);
        let stop = &failure.stop;
        if stop.hop == Some(Hop::Service) && stop.cause.is_none() && stop.class == Class::Permission
        {
            assert_eq!(theirs, "This device can't reach Talia Connect", "{made}");
            assert_eq!(ours, "Talia Connect returned an error", "{made}");
        } else {
            assert_eq!(ours, theirs, "{made}");
        }
        let hop = match made["hop"].as_str().expect("a hop") {
            "relay" => Hop::Service,
            "tunnel" => Hop::Tunnel,
            "server" => Hop::Machine,
            other => panic!("{other}"),
        };
        assert_eq!(stop.hop, Some(hop), "{made}");
        let status = made["httpStatus"].as_u64();
        assert_eq!(stop.status.map(u64::from), status, "{made}");
        let known = made["cause"].as_str().filter(|cause| *cause != "unknown");
        assert_eq!(stop.cause.is_some(), known.is_some(), "{made}");
    }

    #[test]
    fn it_failed_where_upstream_says_it_did() {
        let upstream = include_str!("../../tests/upstream/expected/diagnosis.json");
        let upstream: Value = serde_json::from_str(upstream).expect("upstream's answers");
        let list = |name: &str| upstream[name].as_array().expect("a list").clone();
        for made in list("service") {
            let body = talia_json::stringify(&made["body"]);
            stops(&made, &Refusal::of_service(400, body.as_bytes()).into());
        }
        for made in list("statuses") {
            let status = u16::try_from(made["status"].as_u64().expect("a status"));
            let refusal = Refusal::of_service(status.expect("a status"), b"<html>");
            stops(&made, &refusal.into());
        }
        for made in list("machine") {
            let body = talia_json::stringify(&made["body"]);
            let refusal = Refusal::of_machine(400, body.as_bytes());
            // Upstream says of it since the version that the answers are of that
            // it returned an error.
            if made["body"]["_tag"] == "EnvironmentInternalError" {
                assert_eq!(refusal.stop.cause, Some(Cause::ServerError));
                let headline = crate::offline::headline("Workshop", &refusal.into());
                assert_eq!(headline, "talia on Workshop returned an error");
                continue;
            }
            stops(&made, &refusal.into());
        }
        let unanswered = &upstream["unanswered"];
        stops(&unanswered["service"], &Refusal::unreachable().into());
        stops(&unanswered["serviceInTime"], &Refusal::silent().into());
        for made in ["tunnel", "tunnelInTime"] {
            stops(&unanswered[made], &Refusal::machine_away("Gone.").into());
        }
        // At an address of its own: this device may be what is off line.
        for (made, none) in [
            ("machine", NoAnswer::Unreachable("gone".to_owned())),
            ("machineInTime", NoAnswer::Silent),
        ] {
            let failure = Failure::from(none.of_machine(true));
            assert_eq!(failure.stop, Stop::UNREACHABLE);
            let ours = crate::offline::headline("Workshop", &failure);
            assert_eq!(ours, named(&unanswered[made]["headline"]));
        }
    }

    #[test]
    fn a_word_that_this_app_does_not_know_is_no_cause_and_hides_nothing() {
        let endpoint = |failure: Value, status: Value| {
            let body = json!({
                "_tag": "RelayEnvironmentEndpointUnavailableError", "traceId": "trace-1",
                "reason": "endpoint_request_failed",
                "endpointFailure": failure, "endpointStatus": status,
            });
            Refusal::of_service(502, talia_json::stringify(&body).as_bytes())
        };
        let odd = [
            (json!("tunnel_dwon"), json!("530")),
            (json!("moon_in_the_way"), json!(-1)),
            (json!({"kind": "dns"}), json!(1_000_000)),
            (Value::Null, Value::Null),
            (json!(7), json!([])),
        ];
        for (failure, status) in odd {
            let refusal = endpoint(failure, status);
            assert_eq!(
                refusal.words,
                "Relay could not reach the environment endpoint (endpoint_request_failed)."
            );
            assert_eq!(refusal.trace(), Some("trace-1"));
            assert_eq!(refusal.stop, Stop::at(Hop::Tunnel));
        }
        let known = endpoint(json!("tunnel_down"), json!(530));
        assert_eq!(known.stop.cause, Some(Cause::TunnelDown));

        let machine = |more: &str, said: Value| {
            let mut body = json!({"_tag": "EnvironmentAuthInvalidError", "traceId": "trace-1",
                "reason": "invalid_credential"});
            body[more] = said;
            Refusal::of_machine(401, talia_json::stringify(&body).as_bytes())
        };
        for more in ["dpopFailureReason", "credentialFailureReason"] {
            for said in [json!("made_up_later"), json!(4), json!({})] {
                let refusal = machine(more, said);
                assert!(
                    refusal
                        .words
                        .starts_with("The environment credential is invalid.")
                );
                assert_eq!(refusal.trace(), Some("trace-1"));
                let unknown = Stop::at(Hop::Machine).class(Class::Authentication);
                assert_eq!(refusal.stop, unknown);
            }
        }
    }

    /// What answers in front of the machine is not taken for the machine.
    #[test]
    fn an_answer_that_is_not_talias_names_no_place() {
        let failure = Failure::from(Refusal::of_machine(530, b"<html>error code: 1033"));
        assert_eq!(failure.stop, Stop::default().status(530));
        let ours = crate::offline::headline("Workshop", &failure);
        assert_eq!(ours, "talia on Workshop did not answer");
    }
}
