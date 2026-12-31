//! Why a connection over SSH failed: what another try may mend and what it does not. It is read
//! from `ssh`'s own words and its exit code, as `ssh` says it in no other way (upstream takes
//! everything but "cancel" for a failure that passes, `sshPreparationError` in the web app's
//! `connection/platform.ts`).
//!
//! The words come from three: `ssh`, the system (`strerror`, which is other on a Mac) and, before
//! the sign-in, the other machine's banner. So a refusal goes before everything, and a line
//! counts as the network's only where it begins as `ssh` begins it. One that is misread as the
//! network's costs a try now and then and never a question: that is for the app to see to.

use super::SshError;
use crate::failure::OverSsh;

/// What the end of `ssh` was about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    SignIn,
    HostKey,
    Away,
    Unknown,
}

/// `ssh`'s own errors. Any other code is that of what was run on the other machine.
const OWN: i32 = 255;

/// What the system and `ssh` call it when the network or the other machine is not there, on Linux and on
/// a Mac.
const REASONS: [&str; 17] = [
    "connection refused",
    "connection timed out",
    "operation timed out",
    "no route to host",
    "network is unreachable",
    "network is down",
    "host is down",
    "host is unreachable",
    "connection reset by peer",
    "connection closed by remote host",
    "broken pipe",
    "closed by remote host",
    "software caused connection abort",
    "can't assign requested address",
    "cannot assign requested address",
    "not responding",
    "timed out",
];

/// How the lines begin that `ssh` writes about its connection; one of [`REASONS`] follows.
const LINES: [&str; 10] = [
    "kex_exchange_identification:",
    "ssh_exchange_identification:",
    "banner exchange:",
    "ssh_dispatch_run_fatal: connection to ",
    "packet_write_wait: connection to ",
    "client_loop: send disconnect:",
    "read from remote host ",
    "write failed:",
    "timeout, server ",
    "connection to ",
];

/// The name of the reason in `ssh`'s words, if it is one of the known ones: for the log, which gets
/// nothing else of them.
#[must_use]
pub fn known_reason(words: &str) -> Option<&'static str> {
    let words = words.to_lowercase();
    if words.contains("could not resolve hostname") {
        return Some("name not found");
    }
    REASONS.into_iter().find(|reason| words.contains(reason))
}

/// Whether a line in small letters says that the network or the other machine was not there. Behind a
/// program of the person's settings (`ProxyCommand`) the end of that program says nothing of why.
fn is_network(line: &str, behind_program: bool) -> bool {
    let has_reason = || REASONS.iter().any(|reason| line.contains(reason));
    // Whatever the system says here, no sign-in was begun.
    line.starts_with("ssh: connect to host ")
        || line.starts_with("ssh: could not resolve hostname ")
        // The machine in between says it of the one behind it.
        || (line.starts_with("channel ") && line.contains("open failed: connect failed"))
        || line == "connection timed out during banner exchange"
        || (!behind_program
            && (line.starts_with("connection closed by ")
                || line.starts_with("connection reset by ")
                || (LINES.iter().any(|begin| line.starts_with(begin)) && has_reason())))
}

pub(super) fn end(said: &str, code: Option<i32>) -> End {
    if code != Some(OWN) {
        return End::Unknown;
    }
    let said = said.to_lowercase();
    if said.contains("host key verification failed") {
        return End::HostKey;
    }
    // With the bracket it is the sign-in: a system may also permit no connection.
    let refused = [
        "permission denied (",
        "too many authentication failures",
        "authentication failed",
        "no supported authentication methods",
    ];
    if refused.iter().any(|words| said.contains(words)) {
        return End::SignIn;
    }
    let behind_program = said.contains("unknown port 65535");
    if { said.lines() }.any(|line| is_network(line.trim(), behind_program)) {
        End::Away
    } else {
        End::Unknown
    }
}

/// Whether another try may do what this one did not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Again {
    Yes,
    /// Nobody knows. Not where it might ask the person something.
    Unasked,
    No,
}

impl SshError {
    #[must_use]
    pub fn again(&self) -> Again {
        match self {
            Self::Away(_) | Self::Updating(_) => Again::Yes,
            Self::Failed(_) => Again::Unasked,
            Self::NoHost
            | Self::Port
            | Self::Name(_)
            | Self::Cancelled
            | Self::Unanswered(_)
            | Self::SignIn(_)
            | Self::HostKey(_)
            | Self::OtherServer(_)
            | Self::Refused(_)
            | Self::NoProgram(_) => Again::No,
        }
    }

    /// What it is called where the connection is shown.
    #[must_use]
    pub fn kind(&self) -> OverSsh {
        match self {
            Self::Away(_) => OverSsh::Away,
            Self::Updating(_) => OverSsh::Updating,
            Self::Cancelled => OverSsh::Cancelled,
            Self::Unanswered(_) => OverSsh::Asks,
            Self::SignIn(_) => OverSsh::SignIn,
            Self::HostKey(_) => OverSsh::HostKey,
            Self::OtherServer(_) => OverSsh::OtherServer,
            Self::NoProgram(_) => OverSsh::NoProgram,
            Self::Failed(_) | Self::Refused(_) | Self::NoHost | Self::Port | Self::Name(_) => {
                OverSsh::Unknown
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As OpenSSH writes them (9.6 on Linux; those of a Mac by its `strerror` and OpenSSH's source).
    #[test]
    fn the_network_and_the_other_machine_are_told_from_a_refusal() {
        let away = [
            "ssh: connect to host box port 22: Connection refused\r\n",
            "ssh: connect to host box port 22: Connection timed out",
            "ssh: connect to host box port 22: Operation timed out",
            "ssh: connect to host box port 22: No route to host",
            "ssh: connect to host box port 22: Network is unreachable",
            "ssh: connect to host box port 22: Network is down",
            "ssh: connect to host box port 22: Host is down",
            "ssh: connect to host box port 22: Undefined error: 0",
            // The system's word on the network, and no sign-in.
            "ssh: connect to host box port 22: Permission denied",
            "ssh: connect to host box port 22: Operation not permitted",
            "ssh: Could not resolve hostname box: Name or service not known",
            "ssh: Could not resolve hostname box: Temporary failure in name resolution",
            "ssh: Could not resolve hostname box: nodename nor servname provided, or not known",
            "kex_exchange_identification: Connection closed by remote host\n\
             Connection closed by 192.0.2.7 port 22",
            "kex_exchange_identification: read: Connection reset by peer\n\
             Connection reset by 192.0.2.7 port 22",
            "ssh_exchange_identification: Connection closed by remote host",
            "Connection timed out during banner exchange\n\
             Connection to 192.0.2.7 port 22 timed out",
            "Connection closed by 192.0.2.7 port 22",
            "ssh_dispatch_run_fatal: Connection to 192.0.2.7 port 22: Operation timed out",
            "client_loop: send disconnect: Broken pipe",
            "Timeout, server 192.0.2.7 not responding.",
            "Connection to 192.0.2.7 closed by remote host.",
            "Read from remote host 192.0.2.7: Connection reset by peer",
            // Over a machine in between.
            "channel 0: open failed: connect failed: No route to host\n\
             stdio forwarding failed\nConnection closed by UNKNOWN port 65535",
            "ssh: connect to host gate port 22: Connection refused\n\
             kex_exchange_identification: Connection closed by remote host\n\
             Connection closed by UNKNOWN port 65535",
            "** Welcome. Authorized use only. **\nConnection closed by 192.0.2.7 port 22",
        ];
        for words in away {
            assert_eq!(end(words, Some(255)), End::Away, "{words}");
        }
        let refused = [
            "me@box: Permission denied (publickey).",
            "me@box: Permission denied (publickey,password,keyboard-interactive).",
            "Received disconnect from 192.0.2.7 port 22:2: Too many authentication failures\n\
             Disconnected from 192.0.2.7 port 22",
            "sign_and_send_pubkey: signing failed for ED25519 \"key\" from agent: agent refused \
             operation\nme@box: Permission denied (publickey).",
            // At the machine in between.
            "me@gate: Permission denied (publickey).\n\
             kex_exchange_identification: Connection closed by remote host\n\
             Connection closed by UNKNOWN port 65535",
        ];
        for words in refused {
            assert_eq!(end(words, Some(255)), End::SignIn, "{words}");
        }
        let keys = [
            "Host key verification failed.",
            "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n\
             Host key for box has changed and you have requested strict checking.\n\
             Host key verification failed.",
            "No ED25519 host key is known for box and you have requested strict checking.\n\
             Host key verification failed.",
            "Host key verification failed.\n\
             kex_exchange_identification: Connection closed by remote host\n\
             Connection closed by UNKNOWN port 65535",
        ];
        for words in keys {
            assert_eq!(end(words, Some(255)), End::HostKey, "{words}");
        }
        let unknown = [
            "",
            "Connection closed by UNKNOWN port 65535",
            "Unable to negotiate with 192.0.2.7 port 22: no matching host key type found. Their \
             offer: ssh-rsa",
            "ssh_dispatch_run_fatal: Connection to 192.0.2.7 port 22: incorrect signature",
            "/home/me/.ssh/config: line 3: Bad configuration option: hots",
            "Tonight the network is down for an hour.",
        ];
        for words in unknown {
            assert_eq!(end(words, Some(255)), End::Unknown, "{words}");
        }
    }

    /// `ssh` ends with the code of what it ran there, whose words may say anything.
    #[test]
    fn what_was_run_there_says_nothing_of_the_connection() {
        let words = "Connection closed by 192.0.2.7 port 22";
        for code in [Some(1), Some(127), None] {
            assert_eq!(end(words, code), End::Unknown);
            assert_eq!(end("Permission denied (publickey).", code), End::Unknown);
        }
    }

    #[test]
    fn the_log_gets_no_name_of_a_machine() {
        let said = "ssh: connect to host box port 22: No route to host";
        assert_eq!(known_reason(said), Some("no route to host"));
        let said = "ssh: Could not resolve hostname box: Name or service not known";
        assert_eq!(known_reason(said), Some("name not found"));
        assert_eq!(known_reason("box says no"), None);
    }
}
