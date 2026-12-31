//! Where an attempt to connect failed and why, as far as somebody said so. Upstream: the fields of
//! `ConnectionFailureFields` in `client-runtime/src/connection/model.ts`.
//!
//! What nobody said stays `None`: whoever shows it names no place and no cause of its own.

use std::fmt;

use crate::http::HttpError;

/// The parts of the way to a server, in their order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hop {
    /// This one.
    Device,
    /// The connection that this computer's `ssh` makes to the machine.
    Ssh,
    /// Talia Connect.
    Service,
    /// The machine's tunnel.
    Tunnel,
    /// talia on the machine.
    Machine,
}

/// What the attempt went over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Via {
    /// An address of the machine's own.
    #[default]
    Direct,
    /// Talia Connect and the machine's tunnel.
    Connect,
    /// A connection of `ssh`, which the app makes.
    Ssh,
}

/// Why a machine is not reached over SSH. Upstream has words of its own for none of these: there
/// all but a sign-in that was cancelled is "could not prepare the SSH environment".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverSsh {
    /// This computer has no network, so nothing is tried.
    NoNetwork,
    /// The connection was there, and is not any more.
    Ended,
    /// The network or the other machine: another try may do.
    Away,
    /// Another version is being put in the server's place.
    Updating,
    Cancelled,
    /// It asks something that only the person can answer, and it is not asked again unasked.
    Asks,
    SignIn,
    HostKey,
    OtherServer,
    NoProgram,
    /// The connection is there, and the server there crashed.
    Crashed,
    /// The same, and the server ended in order, as when somebody stops it.
    Stopped,
    /// The same, and it is not known why the server is gone, or not this app's to start it.
    Gone,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    // What the service saw on its way to the machine, not what this device sees on its own.
    TunnelDown,
    OriginUnreachable,
    Dns,
    Tls,
    Refused,
    Timeout,
    InvalidResponse,

    ClockSkew,
    SessionExpired,
    SessionRevoked,
    MissingCredential,
    ProofRejected,
    NotLinked,
    ServiceError,
    /// The machine answered that something went wrong in it.
    ServerError,
    TunnelPending,
    TunnelNotEnabled,
    ApprovalPending,
    /// The machine speaks an older version of the protocol than this app.
    Outdated,
    /// And a newer one.
    Newer,
    Ssh(OverSsh),
    /// This computer has no network.
    NoNetwork,
    /// It has one, and nothing on the internet seems to answer over it.
    NoInternet,
    /// The proxy that is set on this computer is away, cannot be used or says no.
    Proxy,
}

impl Cause {
    /// Which end is to be updated, where a machine speaks version `theirs` of the protocol and this
    /// app `ours`.
    pub(crate) fn between(theirs: i64, ours: i64) -> Self {
        if theirs < ours {
            Self::Outdated
        } else {
            Self::Newer
        }
    }

    /// `RelayEnvironmentEndpointFailure`. None for "unknown", and for a word from after this app.
    pub(crate) fn of_endpoint(word: &str) -> Option<Self> {
        Some(match word {
            "tunnel_down" => Self::TunnelDown,
            "origin_unreachable" => Self::OriginUnreachable,
            "dns" => Self::Dns,
            "tls" => Self::Tls,
            "refused" => Self::Refused,
            "timeout" => Self::Timeout,
            "invalid_response" => Self::InvalidResponse,
            _ => return None,
        })
    }

    /// `DpopFailureReason`, the same way.
    pub(crate) fn of_proof(word: &str) -> Option<Self> {
        Some(match word {
            "time_window" => Self::ClockSkew,
            "key_mismatch" | "request_mismatch" | "token_mismatch" | "replay" | "invalid_proof" => {
                Self::ProofRejected
            }
            _ => return None,
        })
    }

    /// As upstream calls it, for whoever reads what was copied.
    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::TunnelDown => "tunnel_down",
            Self::OriginUnreachable => "origin_unreachable",
            Self::Dns => "dns",
            Self::Tls => "tls",
            Self::Refused => "refused",
            Self::Timeout => "timeout",
            Self::InvalidResponse => "invalid_response",
            Self::ClockSkew => "clock_skew",
            Self::SessionExpired => "session_expired",
            Self::SessionRevoked => "session_revoked",
            Self::MissingCredential => "missing_credential",
            Self::ProofRejected => "dpop_proof_rejected",
            Self::NotLinked => "not_linked",
            Self::ServiceError => "relay_error",
            Self::ServerError => "server_error",
            Self::TunnelPending => "tunnel_pending",
            Self::TunnelNotEnabled => "tunnel_not_enabled",
            Self::ApprovalPending => "approval_pending",
            Self::Outdated => "outdated",
            // Upstream has no word for these.
            Self::Newer => "newer",
            Self::NoNetwork => "no_network",
            Self::NoInternet => "no_internet",
            Self::Proxy => "proxy",
            Self::Ssh(how) => match how {
                OverSsh::NoNetwork => "ssh_no_network",
                OverSsh::Ended => "ssh_ended",
                OverSsh::Away => "ssh_unreachable",
                OverSsh::Updating => "ssh_updating",
                OverSsh::Cancelled => "ssh_cancelled",
                OverSsh::Asks => "ssh_asks",
                OverSsh::SignIn => "ssh_sign_in_refused",
                OverSsh::HostKey => "ssh_host_key",
                OverSsh::OtherServer => "ssh_other_server",
                OverSsh::NoProgram => "ssh_no_talia",
                OverSsh::Crashed => "ssh_server_crashed",
                OverSsh::Stopped => "ssh_server_stopped",
                OverSsh::Gone => "ssh_server_gone",
                OverSsh::Unknown => "ssh_unknown",
            },
        }
    }
}

/// What kind of failure it is, for where no cause is known (`reason` in upstream's errors).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Class {
    /// Nothing came back, at all or in time.
    Unreachable,
    Authentication,
    Permission,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stop {
    pub hop: Option<Hop>,
    pub cause: Option<Cause>,
    pub class: Class,
    /// Of the HTTP answer that said so.
    pub status: Option<u16>,
}

impl Stop {
    /// Nobody could say where nothing came back from.
    pub(crate) const UNREACHABLE: Self = Self {
        hop: None,
        cause: None,
        class: Class::Unreachable,
        status: None,
    };

    /// This computer's own proxy.
    pub(crate) fn by_a_proxy() -> Self {
        let device = Self::at(Hop::Device).class(Class::Unreachable);
        device.cause(Cause::Proxy)
    }

    #[must_use]
    pub fn at(hop: Hop) -> Self {
        Self {
            hop: Some(hop),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn class(self, class: Class) -> Self {
        Self { class, ..self }
    }

    #[must_use]
    pub fn cause(self, cause: impl Into<Option<Cause>>) -> Self {
        Self {
            cause: cause.into(),
            ..self
        }
    }

    pub(crate) fn status(self, status: impl Into<Option<u16>>) -> Self {
        Self {
            status: status.into(),
            ..self
        }
    }

    /// Whether the way to the machine failed, and not the machine: nothing came back, or what stands
    /// before it, a proxy or the outer end of the tunnel, says that it does not get there (Cloudflare
    /// has 520 to 530 for its own). The server itself says 503 while it starts or stops, where another
    /// try helps too. Who else answered would be named.
    pub(crate) fn is_of_the_way(&self) -> bool {
        let is_before_it = matches!(self.status, Some(502..=504 | 520..=530));
        self.class == Class::Unreachable || (self.hop.is_none() && is_before_it)
    }
}

/// What a device shows that waits to be approved, so that a person can compare it. It is for this
/// screen only.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(String);

impl Code {
    #[must_use]
    pub fn new(code: &str) -> Self {
        Self(code.to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Code(..)")
    }
}

/// `words` and the code that belongs to them, as they are shown.
pub(crate) fn write_shown(
    f: &mut fmt::Formatter<'_>,
    words: &str,
    code: Option<&Code>,
) -> fmt::Result {
    f.write_str(words)?;
    match code {
        Some(Code(code)) => write!(f, " It shows code {code}."),
        None => Ok(()),
    }
}

/// Why there is no connection. Shown (`Display`) it is a sentence for people.
#[derive(Clone, PartialEq, Eq)]
pub struct Failure {
    /// Without the code, but it may name an address.
    pub words: String,
    pub code: Option<Code>,
    pub stop: Stop,
    pub via: Via,
    /// What the service or the machine calls the request that failed.
    pub trace: Option<String>,
    /// Something of `words` may be another program's own, who can write there what it likes: they
    /// are shown, and never copied for others.
    pub foreign: bool,
}

impl Failure {
    #[must_use]
    pub fn new(words: impl Into<String>, stop: Stop) -> Self {
        Self {
            words: words.into(),
            code: None,
            stop,
            via: Via::Direct,
            trace: None,
            foreign: false,
        }
    }

    /// The machine is not reached over SSH. `words` may be those of `ssh` and of the machine.
    #[must_use]
    pub fn over_ssh(words: impl Into<String>, how: OverSsh) -> Self {
        let hop = match how {
            OverSsh::NoNetwork => Hop::Device,
            OverSsh::Updating
            | OverSsh::OtherServer
            | OverSsh::NoProgram
            | OverSsh::Crashed
            | OverSsh::Stopped
            | OverSsh::Gone => Hop::Machine,
            _ => Hop::Ssh,
        };
        Self {
            via: Via::Ssh,
            foreign: true,
            ..Self::new(words, Stop::at(hop).cause(Cause::Ssh(how)))
        }
    }

    /// The server does not take what pairing gave.
    #[must_use]
    pub fn sign_in() -> Self {
        let stop = Stop::at(Hop::Machine).class(Class::Authentication);
        Self::new(crate::offline::SIGN_IN, stop)
    }

    /// The same failure where this computer's own network explains it: `cause` is
    /// [`Cause::NoNetwork`] or [`Cause::NoInternet`]. None where something answered, or it says more
    /// itself. Where SSH leads to is not known: it may need no internet. The words stay those of what
    /// failed.
    #[must_use]
    pub fn of_the_network(&self, cause: Cause) -> Option<Self> {
        let is_silence = match (self.stop.cause, self.stop.class) {
            (Some(Cause::Ssh(how)), _) => {
                cause == Cause::NoNetwork && matches!(how, OverSsh::Away | OverSsh::Ended)
            }
            (None, Class::Unreachable) => true,
            // A connection that broke says only that.
            (None, Class::Other) => self.stop.hop.is_none() && self.stop.status.is_none(),
            _ => false,
        };
        let stop = Stop::at(Hop::Device).class(Class::Unreachable).cause(cause);
        is_silence.then(|| Self {
            stop,
            ..self.clone()
        })
    }

    /// Nothing is wrong: somebody has to approve this device on the machine.
    #[must_use]
    pub fn awaits_approval(&self) -> bool {
        self.stop.cause == Some(Cause::ApprovalPending)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_shown(f, &self.words, self.code.as_ref())
    }
}

/// Without what it says: that may name an address, and this may be written to a log.
impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Failure")
            .field("stop", &self.stop)
            .field("via", &self.via)
            .finish_non_exhaustive()
    }
}

/// Words that say nothing of where.
impl From<String> for Failure {
    fn from(words: String) -> Self {
        Self::new(words, Stop::default())
    }
}

impl From<&str> for Failure {
    fn from(words: &str) -> Self {
        words.to_owned().into()
    }
}

impl From<HttpError> for Failure {
    fn from(error: HttpError) -> Self {
        let stop = match &error {
            HttpError::Unreachable(..) | HttpError::Silent => Stop::UNREACHABLE,
            HttpError::Proxy(_) => Stop::by_a_proxy(),
            // Who answered is not known: it may be a proxy, or the outer end of the tunnel.
            HttpError::Status(status) => Stop::default().status(status.as_u16()),
            _ => Stop::default(),
        };
        let foreign = matches!(&error, HttpError::Refused(..) | HttpError::Unreadable(_));
        Self {
            foreign,
            ..Self::new(error.to_string(), stop)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computers_proxy_is_not_the_server_nor_the_internet() {
        let from = |error| Failure::from(HttpError::unopened("https://workshop.example", &error));
        let failure = from(crate::proxy::silent());
        assert_eq!(failure.stop, Stop::by_a_proxy());
        assert!(failure.of_the_network(Cause::NoInternet).is_none());
        assert!(failure.words.contains("proxy"), "{}", failure.words);
        let failure = from(std::io::ErrorKind::TimedOut.into());
        assert_eq!(failure.stop, Stop::UNREACHABLE);
    }

    #[test]
    fn what_stands_before_the_machine_is_told_from_it() {
        let of = |status| Stop::default().status(status);
        assert!(Stop::UNREACHABLE.is_of_the_way());
        for status in [502, 503, 504, 522, 530] {
            assert!(of(status).is_of_the_way(), "{status}");
            // The account's service is not asked again and again.
            let service = Stop::at(Hop::Service).status(status);
            assert!(!service.is_of_the_way(), "{status}");
        }
        for status in [400, 404, 500, 501] {
            assert!(!of(status).is_of_the_way(), "{status}");
        }
    }

    #[test]
    fn a_failure_in_a_log_says_neither_its_code_nor_its_words() {
        let mut failure = Failure::new(
            "Approve this device on Workshop.",
            Stop::at(Hop::Machine).cause(Cause::ApprovalPending),
        );
        failure.code = Some(Code::new("AB12-CD34"));
        assert_eq!(
            failure.to_string(),
            "Approve this device on Workshop. It shows code AB12-CD34."
        );
        let logged = format!("{failure:?} {:?}", failure.code);
        assert!(logged.contains("ApprovalPending"), "{logged}");
        for hidden in ["AB12", "CD34", "Workshop"] {
            assert!(!logged.contains(hidden), "{logged}");
        }
    }
}
