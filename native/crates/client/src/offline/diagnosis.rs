//! Why there is no connection, in the web app's words (`connection/diagnosis.ts`), which are in
//! `tests/upstream/expected/diagnosis.json`.

use crate::failure::{Cause, Class, Failure, Hop, Via};

/// What the client says when the server refuses the session.
pub const SIGN_IN: &str = "This server needs a new pairing link.";

/// Which part failed, or failed most likely where nobody said it (`locate`).
fn hop(failure: &Failure) -> Hop {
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
        Cause::TunnelPending => format!("{host}'s tunnel is still being set up"),
        Cause::TunnelNotEnabled => format!("Talia Connect is not turned on for {host}"),
        Cause::TunnelDown => format!("{host}'s tunnel is offline"),
        Cause::OriginUnreachable => format!("Tunnel works, but talia on {host} did not answer"),
        Cause::InvalidResponse => format!("talia on {host} sent an unexpected answer"),
        Cause::Dns => format!("{host}'s tunnel address did not resolve"),
        Cause::Tls => format!("Secure connection to {host}'s tunnel failed"),
        Cause::Refused => format!("{host}'s tunnel refused the connection"),
        Cause::Timeout => format!("{host} did not answer in time"),
    }
}

const SERVICE_ERROR: &str = "Talia Connect returned an error";

fn without_cause(host: &str, hop: Hop, class: Class) -> String {
    match (hop, class) {
        (Hop::Device, _) => "This device could not prepare the connection".to_owned(),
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

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::failure::Stop;

    #[test]
    fn it_names_what_upstream_names() {
        let upstream = include_str!("../../tests/upstream/expected/diagnosis.json");
        let upstream: Value = serde_json::from_str(upstream).expect("upstream's answers");
        let host = upstream["host"].as_str().expect("a machine");
        let made = upstream["headlines"].as_array().expect("a list");
        assert!(made.len() > 100, "{}", made.len());
        for made in made {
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
            if said("via") == Some("relay") {
                failure.via = Via::Connect;
            }
            let ours = headline(host, &failure);
            // It answered, so it was reached.
            let answered = matches!(class, Class::Permission | Class::Other);
            if hop == Some(Hop::Service) && cause.is_none() && answered {
                assert_eq!(ours, SERVICE_ERROR);
                continue;
            }
            let theirs = said("headline").expect("a headline");
            let theirs = theirs
                .replace("T3 Connect", "Talia Connect")
                .replace("T3 Code", "talia");
            assert_eq!(ours, theirs, "{made}");
        }
        assert_eq!(upstream["awaiting"].as_str(), Some(&*awaiting(host)));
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
