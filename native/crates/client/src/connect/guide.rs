//! The guide for trouble with Talia Connect (`docs/connect-troubleshooting.md`), and which of its
//! headings helps with what (upstream's `helpSection` and `connectReachabilityHelpUrl`).

use crate::failure::{Cause, Class, Failure, Hop};

const GUIDE: &str = "https://github.com/talialabs/talia/blob/main/docs/connect-troubleshooting.md";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Tunnel,
    Port,
    Answer,
    Address,
    Device,
    Approval,
    SignIn,
    Account,
    Clock,
    Version,
    Service,
}

impl Section {
    fn anchor(self) -> &'static str {
        match self {
            Self::Tunnel => "the-machines-tunnel-is-offline",
            Self::Port => "port-7844-is-blocked-on-the-machine",
            Self::Answer => "the-tunnel-works-but-talia-does-not-answer",
            Self::Address => "the-machines-address-does-not-resolve-or-answer",
            Self::Device => "this-device-cant-reach-talia-connect",
            Self::Approval => "this-device-waits-for-approval",
            Self::SignIn => "the-machine-does-not-accept-the-sign-in",
            Self::Account => "the-machine-is-not-in-your-account",
            Self::Clock => "the-clock-is-off",
            Self::Version => "one-side-has-an-older-talia",
            Self::Service => "talia-connect-returned-an-error",
        }
    }

    pub(crate) fn address(self) -> String {
        format!("{GUIDE}#{}", self.anchor())
    }

    /// For a connection that failed over Talia Connect at `hop`, seen or most likely.
    pub(crate) fn of(hop: Hop, failure: &Failure) -> Self {
        match failure.stop.cause {
            Some(Cause::Outdated | Cause::Newer) => return Self::Version,
            Some(Cause::ClockSkew) => return Self::Clock,
            Some(Cause::ApprovalPending) => return Self::Approval,
            Some(
                Cause::SessionExpired
                | Cause::SessionRevoked
                | Cause::MissingCredential
                | Cause::ProofRejected,
            ) => return Self::SignIn,
            Some(Cause::NotLinked | Cause::TunnelNotEnabled) => return Self::Account,
            Some(Cause::ServiceError) => return Self::Service,
            Some(Cause::TunnelDown | Cause::TunnelPending) => return Self::Tunnel,
            Some(Cause::OriginUnreachable | Cause::InvalidResponse | Cause::ServerError) => {
                return Self::Answer;
            }
            Some(Cause::Dns | Cause::Tls | Cause::Refused | Cause::Timeout) => {
                return Self::Address;
            }
            // The guide is about Talia Connect.
            Some(Cause::Ssh(_) | Cause::NoNetwork | Cause::NoInternet | Cause::Proxy) | None => {}
        }
        match (hop, failure.stop.class) {
            (Hop::Device | Hop::Service, Class::Authentication) => Self::SignIn,
            (Hop::Device | Hop::Ssh, _) | (Hop::Service | Hop::Tunnel, Class::Unreachable) => {
                Self::Device
            }
            // It answered, as in the headline.
            (Hop::Service, _) => Self::Service,
            (Hop::Tunnel, _) => Self::Tunnel,
            (Hop::Machine, Class::Authentication | Class::Permission) => Self::SignIn,
            (Hop::Machine, _) => Self::Answer,
        }
    }

    /// For what the machine found when it looked at its own tunnel from outside. None for a cause from
    /// after this app.
    pub(crate) fn of_look(cause: &str) -> Option<Self> {
        Some(match cause {
            "not_linked" => Self::Account,
            "connector_not_running" | "connector_not_ready" | "no_connector" => Self::Tunnel,
            "edge_unreachable" => Self::Port,
            "origin_unreachable" | "unexpected_response" => Self::Answer,
            "dns_failed" | "timeout" => Self::Address,
            _ => return None,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::Value;

    use super::*;

    const ALL: [Section; 11] = [
        Section::Tunnel,
        Section::Port,
        Section::Answer,
        Section::Address,
        Section::Device,
        Section::Approval,
        Section::SignIn,
        Section::Account,
        Section::Clock,
        Section::Version,
        Section::Service,
    ];

    /// What upstream calls the part of its guide.
    pub(crate) fn upstreams(section: Section) -> &'static str {
        match section {
            Section::Tunnel => "the-hosts-tunnel-is-offline",
            Section::Port => "port-7844-is-blocked-on-the-host",
            Section::Answer => "the-tunnel-works-but-t3-code-does-not-answer",
            Section::Address => "the-t3-connect-address-does-not-resolve-or-answer",
            Section::Device => "this-device-cant-reach-t3-connect",
            // Three headings here for one there.
            Section::Approval | Section::SignIn | Section::Account => {
                "sign-in-account-or-link-problems"
            }
            Section::Clock => "the-clock-is-off",
            Section::Version => "the-host-runs-an-older-t3-code",
            Section::Service => "t3-connect-returned-an-error",
        }
    }

    /// GitHub's name for a heading: small letters, a dash for each space, and no other signs.
    fn anchor(heading: &str) -> String {
        let letters = heading.to_lowercase();
        let letters = letters.chars().filter_map(|letter| match letter {
            ' ' | '-' => Some('-'),
            _ => letter.is_alphanumeric().then_some(letter),
        });
        letters.collect()
    }

    #[test]
    fn every_link_leads_to_a_heading_of_the_guide() {
        let guide = include_str!("../../../../../docs/connect-troubleshooting.md");
        let headings: Vec<String> = { guide.lines() }
            .filter(|line| line.starts_with("## "))
            .map(|line| anchor(line.trim_start_matches('#').trim()))
            .collect();
        for section in ALL {
            let anchor = section.anchor().to_owned();
            assert!(headings.contains(&anchor), "{anchor}");
        }
    }

    #[test]
    fn a_look_leads_to_what_upstream_leads_to() {
        let upstream = include_str!("../../tests/upstream/expected/diagnosis.json");
        let upstream: Value = serde_json::from_str(upstream).expect("upstream's answers");
        let looks = upstream["looks"].as_object().expect("the causes");
        assert_eq!(looks.len(), 9);
        for (cause, theirs) in looks {
            let ours = Section::of_look(cause).expect(cause);
            assert_eq!(Some(upstreams(ours)), theirs.as_str(), "{cause}");
        }
        assert_eq!(Section::of_look("one_from_later"), None);
    }
}
