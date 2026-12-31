//! Why there is no connection, in the web app's words (`connection/diagnosis.ts`), which are in
//! `tests/upstream/expected/diagnosis.json`.

use crate::connection::WayOut;
use crate::failure::{Cause, Class, Failure, Hop, OverSsh, Via};

/// What the client says when the server refuses the session.
pub const SIGN_IN: &str = "This server needs a new pairing link.";

/// Which part failed, or failed most likely where nobody said it (`locate`).
pub(super) fn hop(failure: &Failure) -> Hop {
    let unreachable = failure.stop.class == Class::Unreachable;
    failure.stop.hop.unwrap_or(match failure.via {
        Via::Connect if unreachable => Hop::Tunnel,
        _ => Hop::Machine,
    })
}

/// What failed on the way to `host`, in one line. For a cause that is not known it is the part of
/// the way.
#[must_use]
pub fn headline(host: &str, failure: &Failure) -> String {
    let stop = &failure.stop;
    let Some(cause) = stop.cause else {
        return without_cause(host, hop(failure), stop.class);
    };
    match cause {
        Cause::ApprovalPending => format!("{host} is waiting for someone to approve this device"),
        Cause::Outdated => format!("{host} runs an older talia"),
        // The web app does not know this one.
        Cause::Newer => format!("{host} runs a newer talia"),
        Cause::ClockSkew => "This device's clock is off".to_owned(),
        Cause::SessionExpired => format!("This device's session on {host} expired"),
        Cause::SessionRevoked => format!("This device's access to {host} was revoked"),
        Cause::MissingCredential => {
            format!("talia on {host} did not receive this device's sign-in")
        }
        Cause::ProofRejected if hop(failure) == Hop::Service => {
            "Talia Connect rejected this device's sign-in proof".to_owned()
        }
        Cause::ProofRejected => format!("talia on {host} rejected this device's sign-in proof"),
        Cause::NotLinked => format!("{host} is not linked to your Talia Connect account"),
        Cause::ServiceError => SERVICE_ERROR.to_owned(),
        Cause::ServerError => format!("talia on {host} returned an error"),
        Cause::TunnelPending => format!("{host}'s tunnel is still being set up"),
        Cause::TunnelNotEnabled => format!("Talia Connect is not turned on for {host}"),
        Cause::TunnelDown => format!("{host}'s tunnel is offline"),
        Cause::OriginUnreachable => format!("Tunnel works, but talia on {host} did not answer"),
        Cause::InvalidResponse => format!("talia on {host} sent an unexpected answer"),
        Cause::Dns => format!("{host}'s tunnel address did not resolve"),
        Cause::Tls => format!("Secure connection to {host}'s tunnel failed"),
        Cause::Refused => format!("{host}'s tunnel refused the connection"),
        Cause::Timeout => format!("{host} did not answer in time"),
        Cause::Ssh(how) => over_ssh(host, how),
        // The web app does not know these three.
        Cause::NoNetwork => over_ssh(host, OverSsh::NoNetwork),
        Cause::NoInternet => "This device seems to have no internet".to_owned(),
        Cause::Proxy => format!("The proxy set on this device does not lead to {host}"),
    }
}

fn over_ssh(host: &str, how: OverSsh) -> String {
    match how {
        OverSsh::NoNetwork => "This device has no network".to_owned(),
        OverSsh::Ended => format!("The SSH connection to {host} ended"),
        OverSsh::Away => format!("SSH could not reach {host}"),
        OverSsh::Updating => format!("talia on {host} is being updated"),
        OverSsh::Cancelled => format!("The SSH sign-in to {host} was cancelled"),
        OverSsh::Asks => format!("SSH needs your answer to connect to {host}"),
        OverSsh::SignIn => format!("{host} refused the SSH sign-in"),
        OverSsh::HostKey => format!("SSH could not verify the host key of {host}"),
        OverSsh::OtherServer => format!("Another talia server runs on {host} now"),
        OverSsh::NoProgram => format!("talia is not installed on {host}"),
        OverSsh::Crashed => format!("talia on {host} crashed"),
        OverSsh::Stopped => format!("talia on {host} has ended"),
        OverSsh::Gone => format!("talia on {host} does not run"),
        OverSsh::Unknown => format!("The SSH connection to {host} failed"),
    }
}

const SERVICE_ERROR: &str = "Talia Connect returned an error";

fn without_cause(host: &str, hop: Hop, class: Class) -> String {
    match (hop, class) {
        (Hop::Device, _) => "This device could not prepare the connection".to_owned(),
        (Hop::Ssh, _) => over_ssh(host, OverSsh::Unknown),
        (Hop::Service, Class::Authentication) => {
            "Talia Connect did not accept this device's sign-in".to_owned()
        }
        (Hop::Service, Class::Unreachable) => "This device can't reach Talia Connect".to_owned(),
        // The web app says here as well that it cannot be reached, although it answered.
        (Hop::Service, _) => SERVICE_ERROR.to_owned(),
        // The service already reached the machine when this device fails on its own.
        (Hop::Tunnel, Class::Unreachable) => format!("This device can't reach {host}'s tunnel"),
        (Hop::Tunnel, _) => format!("Talia Connect could not reach {host}'s tunnel"),
        (Hop::Machine, Class::Permission) => {
            format!("This device does not have permission to access {host}")
        }
        (Hop::Machine, Class::Authentication) => {
            format!("talia on {host} did not accept this device")
        }
        (Hop::Machine, _) => format!("talia on {host} did not answer"),
    }
}

/// Why no more attempts are made, the reason first: a closed notice has room for no more than a few
/// words beside "Workshop is offline". The web app says nothing there.
#[must_use]
pub fn in_short(host: &str, failure: &Failure, way_out: WayOut) -> String {
    let stop = &failure.stop;
    let reason = match (stop.cause, stop.hop, stop.class) {
        (Some(Cause::SessionExpired), ..) => "Session expired.",
        (Some(Cause::SessionRevoked), ..) => "Access revoked.",
        (Some(Cause::MissingCredential), ..) => "Sign-in not received.",
        (Some(Cause::ProofRejected), ..) => "Sign-in proof rejected.",
        (Some(Cause::ClockSkew), ..) => return "This device's clock is off.".to_owned(),
        (Some(Cause::Outdated), ..) => return "It runs an older talia.".to_owned(),
        (Some(Cause::Newer), ..) => return "It runs a newer talia.".to_owned(),
        (Some(Cause::NotLinked), ..) => return "Not linked to your account.".to_owned(),
        (Some(Cause::TunnelNotEnabled), ..) => {
            return "Talia Connect is not turned on there.".to_owned();
        }
        // The button beside it makes another try.
        (Some(Cause::Ssh(how)), ..) => {
            return match how {
                OverSsh::Cancelled => "SSH sign-in cancelled.",
                OverSsh::Asks => "SSH needs your answer.",
                OverSsh::SignIn => "SSH sign-in refused.",
                OverSsh::HostKey => "SSH host key not verified.",
                OverSsh::OtherServer => "Another talia server runs there.",
                OverSsh::NoProgram => "talia is not installed there.",
                OverSsh::Crashed => "talia crashed there.",
                OverSsh::Stopped => "talia has ended there.",
                OverSsh::Gone => "talia does not run there.",
                OverSsh::NoNetwork => "This device has no network.",
                _ => "SSH did not connect.",
            }
            .to_owned();
        }
        (None, Some(Hop::Machine), Class::Authentication) => "Sign-in refused.",
        (None, Some(Hop::Machine), Class::Permission) => "No permission.",
        // Then they are talia's own words for what is wrong.
        (None, None | Some(Hop::Device), _) => return failure.to_string(),
        _ => return headline(host, failure),
    };
    let helps = match way_out {
        WayOut::Pair => " Pair again.",
        WayOut::SignIn => " Sign in again.",
        WayOut::None | WayOut::Link if failure.via == Via::Connect => {
            " Reconnect, or sign in again."
        }
        WayOut::None | WayOut::Link => "",
    };
    format!("{reason}{helps}")
}

/// The same while it is tried again: what went wrong last, in a few words that are the same after each
/// attempt that fails in the same way. The machine's name stands before them.
#[must_use]
pub fn meanwhile(host: &str, failure: &Failure) -> String {
    let stop = &failure.stop;
    let words = match (stop.cause, hop(failure), stop.class) {
        (Some(Cause::NoNetwork), ..) => "This device has no network.",
        (Some(Cause::NoInternet), ..) => "No internet here, it seems.",
        (Some(Cause::Proxy), ..) => "This device's proxy does not lead there.",
        (Some(Cause::Ssh(how)), ..) => match how {
            OverSsh::Away => "SSH does not reach it.",
            OverSsh::Ended => "The SSH connection ended.",
            OverSsh::Updating => "talia is being updated there.",
            _ => return in_short(host, failure, WayOut::None),
        },
        (Some(Cause::TunnelDown), ..) => "Its tunnel is offline.",
        (Some(Cause::TunnelPending), ..) => "Its tunnel is being set up.",
        (Some(Cause::OriginUnreachable), ..) => "talia does not answer there.",
        (Some(Cause::Timeout), ..) => "It does not answer.",
        (Some(Cause::Dns | Cause::Tls | Cause::Refused), ..)
        | (None, Hop::Tunnel, Class::Unreachable) => "Its tunnel does not answer.",
        (Some(Cause::ServerError), ..) => "talia has an error there.",
        (None, Hop::Service, Class::Unreachable) => "Talia Connect does not answer.",
        (Some(Cause::ServiceError), ..) | (None, Hop::Service, Class::Other) => {
            "Talia Connect has an error."
        }
        (None, Hop::Machine, Class::Other) if stop.status.is_some() => "It answers with an error.",
        (None, Hop::Machine, Class::Unreachable | Class::Other) => "It does not answer.",
        _ => return format!("{}.", headline(host, failure)),
    };
    words.to_owned()
}

/// Said instead of a fault while the machine waits for somebody to approve this device.
#[must_use]
pub fn awaiting(host: &str) -> String {
    format!("{host} is waiting to approve this device")
}

/// The countdown to the next attempt, `left` milliseconds from now.
#[must_use]
pub fn countdown(left: i64) -> String {
    let seconds = (left + 999).div_euclid(1_000);
    if seconds > 0 {
        format!("Trying again in {seconds}s")
    } else {
        "Trying again".to_owned()
    }
}

/// What upstream's own code says, for the tests of this module and of `details.rs`.
#[cfg(test)]
pub(super) mod recorded {
    use serde_json::Value;

    use crate::failure::{Cause, Class, Code, Failure, Hop, Stop, Via};

    pub(crate) fn upstream() -> Value {
        let upstream = include_str!("../../tests/upstream/expected/diagnosis.json");
        serde_json::from_str(upstream).expect("upstream's answers")
    }

    pub(crate) fn in_our_words(theirs: &str) -> String {
        theirs
            .replace("T3 Connect", "Talia Connect")
            .replace("T3 Code", "talia")
            .replace("`t3 ", "`talia ")
    }

    /// The failure that one of the "headlines" was made of.
    pub(crate) fn recorded(made: &Value) -> Failure {
        let said = |name: &str| made[name].as_str();
        let hop = said("hop").map(|hop| match hop {
            "device" => Hop::Device,
            "relay" => Hop::Service,
            "tunnel" => Hop::Tunnel,
            "server" => Hop::Machine,
            other => panic!("{other}"),
        });
        let class = match said("reason").expect("a reason") {
            "network" | "timeout" | "transport" => Class::Unreachable,
            "authentication" => Class::Authentication,
            "permission" => Class::Permission,
            _ => Class::Other,
        };
        let cause = said("cause").and_then(|cause| {
            Some(match cause {
                "unknown" => return None,
                "clock_skew" => Cause::ClockSkew,
                "session_expired" => Cause::SessionExpired,
                "session_revoked" => Cause::SessionRevoked,
                "missing_credential" => Cause::MissingCredential,
                "dpop_proof_rejected" => Cause::ProofRejected,
                "not_linked" => Cause::NotLinked,
                "relay_error" => Cause::ServiceError,
                "tunnel_pending" => Cause::TunnelPending,
                "tunnel_not_enabled" => Cause::TunnelNotEnabled,
                "approval_pending" => Cause::ApprovalPending,
                "outdated" => Cause::Outdated,
                of_endpoint => Cause::of_endpoint(of_endpoint).expect(of_endpoint),
            })
        });
        let stop = Stop {
            hop,
            cause,
            class,
            status: None,
        };
        let mut failure = Failure::new("", stop);
        failure.code = said("verificationCode").map(Code::new);
        if said("via") == Some("relay") {
            failure.via = Via::Connect;
        }
        failure
    }
}

#[cfg(test)]
mod tests {
    use super::recorded::{in_our_words, recorded, upstream};
    use super::*;
    use crate::failure::Stop;

    #[test]
    fn it_names_what_upstream_names() {
        let upstream = upstream();
        let host = upstream["host"].as_str().expect("a machine");
        let made = upstream["headlines"].as_array().expect("a list");
        assert!(made.len() > 100, "{}", made.len());
        for made in made {
            let failure = recorded(made);
            let stop = failure.stop;
            let ours = headline(host, &failure);
            // It answered, so it was reached.
            let answered = matches!(stop.class, Class::Permission | Class::Other);
            if stop.hop == Some(Hop::Service) && stop.cause.is_none() && answered {
                assert_eq!(ours, SERVICE_ERROR);
                continue;
            }
            let theirs = made["headline"].as_str().expect("a headline");
            assert_eq!(ours, in_our_words(theirs), "{made}");
        }
        assert_eq!(upstream["awaiting"].as_str(), Some(&*awaiting(host)));
    }

    #[test]
    fn a_closed_notice_begins_with_the_reason() {
        let short = |stop: Stop, via: Via, way_out: WayOut| {
            let failure = Failure {
                via,
                ..Failure::new("The words of it.", stop)
            };
            in_short("Workshop", &failure, way_out)
        };
        let machine = Stop::at(Hop::Machine).class(Class::Authentication);
        let expired = machine.cause(Cause::SessionExpired);
        assert_eq!(
            short(expired, Via::Direct, WayOut::Pair),
            "Session expired. Pair again."
        );
        assert_eq!(
            short(expired, Via::Connect, WayOut::None),
            "Session expired. Reconnect, or sign in again."
        );
        assert_eq!(
            short(machine, Via::Direct, WayOut::Pair),
            "Sign-in refused. Pair again."
        );
        assert_eq!(
            short(Stop::default(), Via::Direct, WayOut::None),
            "The words of it."
        );
        assert_eq!(
            short(
                Stop::at(Hop::Tunnel).cause(Cause::Dns),
                Via::Connect,
                WayOut::None
            ),
            "Workshop's tunnel address did not resolve"
        );
    }

    #[test]
    fn a_closed_notice_has_a_few_words_while_it_is_tried_again() {
        let says = |stop: Stop, via: Via| {
            let failure = Failure {
                via,
                ..Failure::new("The words of it.", stop)
            };
            meanwhile("Workshop", &failure)
        };
        // Refused, too late or without a word: it stays the same from one attempt to the next.
        for stop in [Stop::UNREACHABLE, Stop::default()] {
            assert_eq!(says(stop, Via::Direct), "It does not answer.");
        }
        let status = Stop::default().status(502);
        assert_eq!(says(status, Via::Direct), "It answers with an error.");
        let service = Stop::at(Hop::Service).class(Class::Unreachable);
        assert_eq!(
            says(service, Via::Connect),
            "Talia Connect does not answer."
        );
        let tunnel = Stop::at(Hop::Tunnel).cause(Cause::TunnelDown);
        assert_eq!(says(tunnel, Via::Connect), "Its tunnel is offline.");
        let ssh = Stop::at(Hop::Ssh).cause(Cause::Ssh(OverSsh::Away));
        assert_eq!(says(ssh, Via::Ssh), "SSH does not reach it.");
    }

    #[test]
    fn this_computers_network_explains_a_silence_and_no_answer() {
        let of = |stop: Stop| {
            let failure = Failure::new("The words of it.", stop);
            failure.of_the_network(Cause::NoInternet)
        };
        let failure = of(Stop::UNREACHABLE).expect("nothing came back");
        assert_eq!(
            headline("Workshop", &failure),
            "This device seems to have no internet"
        );
        assert_eq!(failure.words, "The words of it.");
        assert_eq!(
            meanwhile("Workshop", &failure),
            "No internet here, it seems."
        );
        for answered in [
            Stop::default().status(502),
            Stop::at(Hop::Tunnel).cause(Cause::TunnelDown),
            Stop::at(Hop::Machine).class(Class::Authentication),
            Stop::at(Hop::Machine).cause(Cause::ApprovalPending),
            Stop::at(Hop::Ssh).cause(Cause::Ssh(OverSsh::SignIn)),
        ] {
            assert!(of(answered).is_none(), "{answered:?}");
        }
        // Its host may be in the same room, but without any network it is not reached.
        let away = Stop::at(Hop::Ssh).cause(Cause::Ssh(OverSsh::Away));
        assert!(of(away).is_none());
        let failure = Failure::new("The words of it.", away);
        assert!(failure.of_the_network(Cause::NoNetwork).is_some());
    }

    #[test]
    fn the_seconds_left_are_counted_up_to_the_next_one() {
        assert_eq!(countdown(4_000), "Trying again in 4s");
        assert_eq!(countdown(3_001), "Trying again in 4s");
        assert_eq!(countdown(1), "Trying again in 1s");
        assert_eq!(countdown(0), "Trying again");
        assert_eq!(countdown(-5), "Trying again");
    }
}
