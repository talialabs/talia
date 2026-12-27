//! Where the guide for trouble (`docs/connect-troubleshooting.md`) helps with what a person is told
//! (upstream's `connectReachabilityHelpUrl`).

const GUIDE: &str = "https://github.com/talialabs/talia/blob/main/docs/connect-troubleshooting.md";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    /// The guide from its beginning: how to find out which part it is.
    Stages,
    Tunnel,
    Port,
    Answer,
    Address,
    Account,
}

impl Section {
    fn anchor(self) -> &'static str {
        match self {
            Self::Stages => "when-a-machine-cannot-be-reached-through-talia-connect",
            Self::Tunnel => "the-machines-tunnel-is-offline",
            Self::Port => "port-7844-is-blocked-on-the-machine",
            Self::Answer => "the-tunnel-works-but-talia-does-not-answer",
            Self::Address => "the-machines-address-does-not-resolve-or-answer",
            Self::Account => "the-machine-is-not-in-your-account",
        }
    }

    pub(crate) fn more(self) -> String {
        format!("More info: {GUIDE}#{}", self.anchor())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::reach::Cause;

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
        let guide = include_str!("../../../docs/connect-troubleshooting.md");
        let headings: Vec<String> = { guide.lines() }
            .filter(|line| line.starts_with('#'))
            .map(|line| anchor(line.trim_start_matches('#').trim()))
            .collect();
        for section in [
            Section::Stages,
            Section::Tunnel,
            Section::Port,
            Section::Answer,
            Section::Address,
            Section::Account,
        ] {
            let anchor = section.anchor().to_owned();
            assert!(headings.contains(&anchor), "{anchor}");
        }
    }

    /// Upstream's answers are recorded for the app, which shows the same.
    #[test]
    fn a_look_leads_to_what_upstream_leads_to() {
        let upstream =
            include_str!("../../../native/crates/client/tests/upstream/expected/diagnosis.json");
        let upstream: Value = serde_json::from_str(upstream).unwrap();
        let looks = upstream["looks"].as_object().unwrap();
        let causes = [
            Cause::NotLinked,
            Cause::ConnectorNotRunning,
            Cause::ConnectorNotReady,
            Cause::EdgeUnreachable,
            Cause::NoConnector,
            Cause::OriginUnreachable,
            Cause::DnsFailed,
            Cause::Timeout,
            Cause::UnexpectedResponse,
        ];
        assert_eq!(looks.len(), causes.len());
        for cause in causes {
            let theirs = match cause.section() {
                Section::Stages => "",
                Section::Tunnel => "the-hosts-tunnel-is-offline",
                Section::Port => "port-7844-is-blocked-on-the-host",
                Section::Answer => "the-tunnel-works-but-t3-code-does-not-answer",
                Section::Address => "the-t3-connect-address-does-not-resolve-or-answer",
                Section::Account => "sign-in-account-or-link-problems",
            };
            let name = serde_json::to_value(cause).unwrap();
            assert_eq!(looks[name.as_str().unwrap()], theirs, "{cause:?}");
        }
    }
}
