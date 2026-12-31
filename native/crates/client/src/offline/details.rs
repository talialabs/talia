//! "Details" of a failed connection: the stages of the way and which one failed, what to try, and
//! what is known of it, also as the text that is copied for a report (the web app's
//! `connection/diagnosis.ts`, whose answers are in `tests/upstream/expected/diagnosis.json`).
//!
//! The copied text goes to others. It holds no sign-in, no code and no e-mail address: what another
//! program had a hand in could bring one along, and [`clean`] goes over that. The machine's name is in
//! it, as in the web app's, and that may be a person's ("Robin's laptop").

use url::Url;

use super::diagnosis::{headline, hop};
use crate::connect::guide::Section;
use crate::failure::{Cause, Class, Code, Failure, Hop, OverSsh, Via};
use crate::time::Millis;
use crate::updates::APP_VERSION;
use crate::usage::iso;

/// How far a stage of the way is known to work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Works,
    Failed,
    /// Nobody said where it failed, and here it does most often. The web app calls this failed.
    Probably,
    /// Nothing is wrong: a person has to approve this device there. As above.
    Waits,
    Unchecked,
}

impl Mark {
    /// Beside the stage, for the eye alone.
    #[must_use]
    pub fn sign(self) -> &'static str {
        match self {
            Self::Works => "✓",
            // Not "✕": Inter has none, and a computer without another font draws a box.
            Self::Failed => "×",
            Self::Probably => "?",
            Self::Waits => "…",
            Self::Unchecked => "–",
        }
    }

    /// Behind it. The web app says nothing of one that works.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Works => "",
            Self::Failed => "Failed",
            Self::Probably => "Probably failed",
            Self::Waits => "Waiting for approval",
            Self::Unchecked => "Not checked",
        }
    }

    fn copied(self) -> &'static str {
        match self {
            Self::Works => "ok",
            Self::Failed => "FAILED",
            Self::Probably => "probably failed",
            Self::Waits => "waiting for approval",
            Self::Unchecked => "not checked",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub name: String,
    pub mark: Mark,
}

/// What is known of the connection beside its failure.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Around {
    /// Which attempt runs or was the last one.
    pub attempt: Option<u32>,
    pub retry_at: Option<Millis>,
    /// The version that the machine said last.
    pub server: Option<String>,
}

fn over_connect(failure: &Failure) -> bool {
    failure.via == Via::Connect || matches!(hop(failure), Hop::Service | Hop::Tunnel)
}

/// The parts of the way to `host` in their order.
#[must_use]
pub fn stages(host: &str, failure: &Failure) -> Vec<Stage> {
    let way: &[Hop] = if over_connect(failure) {
        &[Hop::Device, Hop::Service, Hop::Tunnel, Hop::Machine]
    } else if failure.via == Via::Ssh {
        &[Hop::Device, Hop::Ssh, Hop::Machine]
    } else {
        &[Hop::Device, Hop::Machine]
    };
    let at = way.iter().position(|one| *one == hop(failure));
    // That there is no internet is what it looks like, and not seen.
    let known = failure.stop.hop.is_some() && failure.stop.cause != Some(Cause::NoInternet);
    let stage = |(place, one): (usize, &Hop)| Stage {
        name: match one {
            Hop::Device => "This device".to_owned(),
            Hop::Ssh => format!("SSH to {host}"),
            Hop::Service => "Talia Connect".to_owned(),
            Hop::Tunnel => format!("{host} tunnel"),
            Hop::Machine => format!("talia on {host}"),
        },
        mark: match at {
            Some(at) if place == at && failure.awaits_approval() => Mark::Waits,
            Some(at) if place == at && known => Mark::Failed,
            Some(at) if place == at => Mark::Probably,
            Some(at) if place < at && known => Mark::Works,
            _ => Mark::Unchecked,
        },
    };
    way.iter().enumerate().map(stage).collect()
}

/// "What to try", as it stands under the headline: a step that begins with the same sentence goes on
/// where that ends.
#[must_use]
pub fn to_try(host: &str, failure: &Failure) -> Vec<String> {
    let said = format!("{}. ", headline(host, failure));
    let go_on = |step: String| match step.strip_prefix(&said) {
        Some(rest) => rest.to_owned(),
        None => step,
    };
    steps(host, failure).into_iter().map(go_on).collect()
}

/// The same in the web app's words, the likeliest first.
fn steps(host: &str, failure: &Failure) -> Vec<String> {
    let relayed = over_connect(failure);
    let Some(cause) = failure.stop.cause else {
        return without_cause(host, failure, relayed);
    };
    let check = on_the_host(host);
    let turn_on = format!("On {host}, open Settings > Sharing & access and turn Talia Connect on.");
    let pair = format!("Pair it again with a new pairing link from {host}.");
    match cause {
        Cause::ApprovalPending => {
            let code = failure.code.as_ref().map(Code::as_str);
            let which = match code {
                Some(code) => format!("the device showing {code}"),
                None => "this device".to_owned(),
            };
            let code = code.unwrap_or("<code>");
            vec![
                format!(
                    "On a device already connected to {host}, open Settings > Sharing & access and approve {which}."
                ),
                format!("Or run `talia auth connect-device approve {code}` on {host}."),
            ]
        }
        Cause::Outdated => vec![format!("Update talia on {host}.")],
        Cause::Newer => vec!["Update talia on this device.".to_owned()],
        Cause::ClockSkew => vec![format!(
            "Turn on automatic date and time on this device and on {host}, then retry."
        )],
        Cause::SessionExpired if relayed => vec![format!(
            "This device's session on {host} expired. Retry, or sign out of Talia Connect and sign in again."
        )],
        Cause::SessionExpired => {
            vec![format!("This device's session on {host} expired. {pair}")]
        }
        Cause::SessionRevoked if relayed => vec![format!(
            "This device's access to {host} was revoked. Retry, or approve this device again on {host}."
        )],
        Cause::SessionRevoked => {
            vec![format!(
                "This device's access to {host} was revoked. {pair}"
            )]
        }
        Cause::MissingCredential | Cause::ProofRejected if relayed => vec![
            "Retry. If it keeps failing, sign out of Talia Connect and sign in again.".to_owned(),
        ],
        Cause::MissingCredential => vec![format!(
            "Check whether a reverse proxy in front of {host} is stripping the Authorization header, or pair this device again with a new pairing link from {host}."
        )],
        Cause::ProofRejected => vec![format!(
            "Retry. If it keeps failing, check any proxy between this device and {host}, or pair this device again."
        )],
        Cause::NotLinked => vec![
            "Check that this device is signed in to the same Talia Connect account as the host."
                .to_owned(),
            turn_on,
        ],
        Cause::TunnelNotEnabled => vec![turn_on],
        Cause::TunnelPending => vec!["Wait a minute. talia retries on its own.".to_owned(), check],
        Cause::ServiceError => service_error(),
        Cause::ServerError => vec![
            format!("Retry. If it keeps failing, restart talia on {host}."),
            format!(
                "If that doesn't help, copy the diagnostics and check talia's log on {host} for the trace ID."
            ),
        ],
        Cause::TunnelDown => vec![
            format!("Make sure {host} is awake and talia is running on it."),
            check,
            format!(
                "A VPN or Tailscale exit node on {host} can block the tunnel (port 7844). Turn it off or allow the tunnel."
            ),
        ],
        Cause::OriginUnreachable | Cause::InvalidResponse => {
            vec![format!("Open or restart talia on {host}."), check]
        }
        // The service saw these on its way to the machine, so the fix is there.
        Cause::Dns | Cause::Tls | Cause::Refused | Cause::Timeout => {
            vec![format!("Make sure {host} is awake and online."), check]
        }
        Cause::Ssh(how) => over_ssh(host, how),
        Cause::NoNetwork => over_ssh(host, OverSsh::NoNetwork),
        Cause::Proxy => vec![
            "Check the proxy in this device's network settings, and the variables https_proxy and all_proxy that talia was started with.".to_owned(),
            format!("If this device reaches {host} without a proxy, leave its address out of the proxy (no_proxy)."),
        ],
        Cause::NoInternet => vec![
            "See whether a page opens in the browser. If none does, look at the Wi-Fi or the router.".to_owned(),
            "Some networks want a sign-in in the browser first.".to_owned(),
            "A VPN, a firewall or a DNS filter can be the reason too.".to_owned(),
        ],
    }
}

/// Where nothing is tried again by itself, what to press comes first: "Reconnect" is beside it.
fn over_ssh(host: &str, how: OverSsh) -> Vec<String> {
    let all: &[&str] = match how {
        OverSsh::NoNetwork => {
            &["Connect this device to a network. talia tries again as soon as there is one."]
        }
        OverSsh::Ended | OverSsh::Away => &[
            "Make sure {host} is awake and online.",
            "Check this device's network, and the VPN where {host} is behind one.",
        ],
        OverSsh::Updating => &["Wait a minute. talia retries on its own."],
        OverSsh::Cancelled => &["Press Reconnect to sign in over SSH again."],
        OverSsh::Asks => &["Press Reconnect, and answer what SSH asks."],
        OverSsh::SignIn => &[
            "Press Reconnect to sign in again.",
            "If it keeps failing, connect to {host} with `ssh` in a terminal, to see which sign-in it takes.",
        ],
        OverSsh::HostKey => {
            &["Check the host key as the error in Details says, then press Reconnect."]
        }
        OverSsh::OtherServer => &["Remove {host} from this device and add it again."],
        OverSsh::NoProgram => &["Install talia on {host}, then press Reconnect."],
        OverSsh::Crashed => &[
            "Wait a moment. talia is started there again by itself.",
            "If it keeps crashing, run `talia triage` on {host}.",
        ],
        OverSsh::Stopped | OverSsh::Gone => &["Press Reconnect to start it again."],
        OverSsh::Unknown => &[
            "Connect to {host} with `ssh` in a terminal, to see whether that works.",
            "Then try again here.",
        ],
    };
    all.iter()
        .map(|step| step.replace("{host}", host))
        .collect()
}

fn on_the_host(host: &str) -> String {
    format!("On {host}, check Settings > Sharing & access or run `talia connect status`.")
}

fn service_error() -> Vec<String> {
    vec![
        "Wait a few minutes. talia retries on its own.".to_owned(),
        "If it keeps failing, copy the diagnostics and report it.".to_owned(),
    ]
}

fn without_cause(host: &str, failure: &Failure, relayed: bool) -> Vec<String> {
    match (hop(failure), failure.stop.class) {
        // The web app has no such failure: its sign-in ends in a page of its own.
        (Hop::Device, Class::Authentication) => {
            vec!["Sign in to Talia Connect again.".to_owned()]
        }
        (Hop::Device, _) => vec![
            "Restart talia on this device.".to_owned(),
            format!("If it keeps failing, remove {host} from this device and add it again."),
        ],
        (Hop::Ssh, _) => over_ssh(host, OverSsh::Unknown),
        (Hop::Service, Class::Authentication) => {
            vec!["Sign out of Talia Connect and sign in again.".to_owned()]
        }
        (Hop::Service, Class::Unreachable) => vec![
            "Check this device's internet connection.".to_owned(),
            "A VPN, firewall, or ad blocker on this device can block Talia Connect.".to_owned(),
        ],
        // It answered, as in the headline.
        (Hop::Service, _) => service_error(),
        (Hop::Tunnel, Class::Unreachable) => vec![
            "A VPN, firewall, or DNS filter on this device can block the tunnel.".to_owned(),
            "Try another network, or add a direct route such as a Tailscale address.".to_owned(),
        ],
        (Hop::Tunnel, _) => vec![
            format!("Make sure {host} is awake and online."),
            on_the_host(host),
        ],
        (Hop::Machine, Class::Permission) if relayed => vec![format!(
            "This device's sign-in to {host} does not grant the required access. Retry, or sign out of Talia Connect and sign in again."
        )],
        (Hop::Machine, Class::Permission) => vec![format!(
            "This device's sign-in to {host} does not grant the required access. Pair it again with a pairing link from {host} that grants the needed permissions."
        )],
        (Hop::Machine, Class::Authentication) if relayed => vec![format!(
            "talia on {host} did not accept this device's sign-in. Retry, or sign out of Talia Connect and sign in again."
        )],
        (Hop::Machine, Class::Authentication) => vec![format!(
            "This device's sign-in to {host} expired or was revoked. Pair it again with a new pairing link from {host}."
        )],
        (Hop::Machine, _) => vec![
            format!("Make sure talia is running on {host}."),
            "Retry. If it keeps failing, copy the diagnostics.".to_owned(),
        ],
    }
}

fn section(failure: &Failure) -> Option<Section> {
    over_connect(failure).then(|| Section::of(hop(failure), failure))
}

/// The address of the part of the guide that helps with it. None for a way that is not over Talia
/// Connect, which the guide is about.
#[must_use]
pub fn more(failure: &Failure) -> Option<String> {
    section(failure).map(Section::address)
}

/// The one line under the headline: what to try first, or what the failure itself says where that is
/// more. `given_up`: no attempt follows by itself, so its words are talia's own.
#[must_use]
pub fn advice(host: &str, failure: &Failure, given_up: bool) -> String {
    let here = matches!(failure.stop.hop, None | Some(Hop::Device));
    let speaks = given_up && here && failure.stop.cause.is_none();
    if speaks || failure.awaits_approval() {
        return failure.to_string();
    }
    let mut steps = to_try(host, failure).into_iter();
    steps.next().unwrap_or_else(|| failure.to_string())
}

/// What is known, each with its name, for this screen: the words of the failure are whole, and the
/// next attempt is left out, as it is counted down beside "Details". Not that of SSH, which may come
/// minutes later and is not counted down in the machine's row.
#[must_use]
pub fn facts(failure: &Failure, around: &Around) -> Vec<(&'static str, String)> {
    let around = Around {
        retry_at: around.retry_at.filter(|_| failure.via == Via::Ssh),
        ..around.clone()
    };
    told(failure, &around, Some(failure.words.clone()))
}

fn told(failure: &Failure, around: &Around, error: Option<String>) -> Vec<(&'static str, String)> {
    let stop = &failure.stop;
    let cause = stop.cause.map_or_else(
        || match stop.class {
            Class::Unreachable => "network",
            Class::Authentication => "authentication",
            Class::Permission => "permission",
            Class::Other => "not known",
        },
        Cause::wire,
    );
    let route = if over_connect(failure) {
        "Talia Connect"
    } else if failure.via == Via::Ssh {
        "SSH"
    } else {
        "Direct"
    };
    let all = [
        ("Cause", Some(cause.to_owned())),
        ("HTTP status", stop.status.map(|status| status.to_string())),
        ("Attempts", around.attempt.map(|count| count.to_string())),
        ("Next retry", around.retry_at.map(iso)),
        ("Route", Some(route.to_owned())),
        ("App version", Some(APP_VERSION.to_owned())),
        ("Host version", around.server.clone()),
        ("Error", error),
        ("Trace ID", failure.trace.clone()),
    ];
    let known = |(name, value): (&'static str, Option<String>)| Some((name, value?));
    { all.into_iter().filter_map(known) }
        .filter(|(_, value)| !value.is_empty())
        .collect()
}

/// What "Copy diagnostics" copies. Nothing sends it anywhere.
#[must_use]
pub fn copied(host: &str, failure: &Failure, around: &Around) -> String {
    let host = &if host.contains('@') {
        clean(host, None)
    } else {
        host.to_owned()
    };
    let error = if failure.foreign {
        "left out, as it is in the words of another program".to_owned()
    } else {
        clean(&failure.words, failure.code.as_ref())
    };
    let around = Around {
        server: around.server.as_ref().map(|server| clean(server, None)),
        ..around.clone()
    };
    let failure = &Failure {
        trace: failure.trace.clone().filter(|trace| is_trace(trace)),
        ..failure.clone()
    };
    let mut lines = vec![
        format!("talia connection to {host}: {}", headline(host, failure)),
        String::new(),
    ];
    let stages = stages(host, failure).into_iter();
    lines.extend(stages.map(|one| format!("{}: {}", one.name, one.mark.copied())));
    lines.push(String::new());
    let facts = told(failure, &around, Some(error)).into_iter();
    lines.extend(facts.map(|(name, value)| format!("{name}: {value}")));
    if let Some(more) = more(failure) {
        lines.extend([String::new(), format!("More info: {more}")]);
    }
    lines.join("\n")
}

/// Whether it looks like the number of a request. The machine sends it, or a proxy before it, and
/// they can write there what they like.
fn is_trace(trace: &str) -> bool {
    let mut letters = trace.bytes();
    (1..=64).contains(&trace.len()) && letters.all(|one| one.is_ascii_hexdigit() || one == b'-')
}

/// In the place of what is not copied.
const HIDDEN: &str = "[hidden]";
/// An error is one or two sentences.
const LONGEST: usize = 600;

/// `words` without what may be a secret or a person's: codes and tokens, e-mail addresses, and all
/// of an address behind its host. It hides too much rather than too little.
fn clean(words: &str, code: Option<&Code>) -> String {
    let words = match code.map(Code::as_str) {
        Some(code) if !code.is_empty() => words.replace(code, HIDDEN),
        _ => words.to_owned(),
    };
    let mut opens = false;
    let words: Vec<String> = words
        .split_whitespace()
        .map(|word| {
            let name = word.trim_matches(|letter: char| !letter.is_alphanumeric());
            let names_it = ["bearer", "dpop", "basic"]
                .iter()
                .any(|scheme| name.eq_ignore_ascii_case(scheme));
            if std::mem::replace(&mut opens, names_it) {
                HIDDEN.to_owned()
            } else {
                clean_word(word)
            }
        })
        .collect();
    let words = words.join(" ");
    match words.char_indices().nth(LONGEST) {
        Some((end, _)) => format!("{}…", &words[..end]),
        None => words,
    }
}

fn clean_word(word: &str) -> String {
    if let Some(at) = word.find("://") {
        return clean_address(word, at);
    }
    // An e-mail address; a field of JSON; a path, in which a person's folder stands.
    let whole = word.contains(['@', '\\']) || word.contains("\":") || word.matches('/').count() > 1;
    if whole {
        return HIDDEN.to_owned();
    }
    if let Some(at) = word.find(['?', '#', '='])
        && word[at..].contains(char::is_alphanumeric)
    {
        return format!("{}{HIDDEN}", clean_runs(&word[..=at]));
    }
    clean_runs(word)
}

/// The address of a server, whose "://" begins at `at`: its host and port.
fn clean_address(word: &str, at: usize) -> String {
    let before = word[..at].rfind(|letter: char| !letter.is_ascii_alphanumeric());
    // What stands there is one letter, of any length.
    let start = before.map_or(0, |last| {
        last + word[last..].chars().next().map_or(0, char::len_utf8)
    });
    let end = word.trim_end_matches(|letter: char| !letter.is_alphanumeric() && letter != '/');
    let address = word
        .get(start..end.len())
        .and_then(|one| Url::parse(one).ok());
    let host = address.as_ref().and_then(Url::host_str);
    let (Some(address), Some(host)) = (&address, host) else {
        return HIDDEN.to_owned();
    };
    let port = address.port().map(|port| format!(":{port}"));
    format!(
        "{}{}://{host}{}",
        clean_runs(&word[..start]),
        address.scheme(),
        port.unwrap_or_default()
    )
}

fn clean_runs(word: &str) -> String {
    let of_run = |letter: char| letter.is_alphanumeric() || "_-+/~".contains(letter);
    let mut clean = String::new();
    let mut rest = word;
    while let Some(first) = rest.chars().next() {
        let same = of_run(first);
        let end = rest
            .find(|letter: char| of_run(letter) != same)
            .unwrap_or(rest.len());
        let (run, after) = rest.split_at(end);
        clean.push_str(if same && is_opaque(run) { HIDDEN } else { run });
        rest = after;
    }
    clean
}

/// Whether nobody would write this by hand: a token, a key, or a code as `K7QX-29MD`.
fn is_opaque(run: &str) -> bool {
    let count = |of: fn(char) -> bool| run.chars().filter(|letter| of(*letter)).count();
    let (digits, small, large) = (
        count(char::is_numeric),
        count(char::is_lowercase),
        count(char::is_uppercase),
    );
    let mixed = small > 0 && large > 0;
    match run.chars().count() {
        0..8 => false,
        // As ECONNREFUSED: no code of a server has one of these two letters (`CODE_ALPHABET`).
        8..20 if run.chars().all(char::is_uppercase) && run.contains(['I', 'O']) => false,
        8.. if small == 0 && large > 1 => true,
        8..20 => mixed && digits > 0,
        _ => mixed || digits > 0,
    }
}

#[cfg(test)]
mod tests {
    use super::super::diagnosis::recorded::{in_our_words, recorded, upstream};
    use super::*;
    use crate::connect::guide::tests::upstreams;
    use crate::failure::Stop;

    #[test]
    fn the_stages_and_the_steps_are_upstreams() {
        let upstream = upstream();
        let host = upstream["host"].as_str().expect("a machine");
        let label = |hop: &str| in_our_words(upstream["labels"][hop].as_str().expect(hop));
        let mut compared = 0;
        for made in upstream["headlines"].as_array().expect("a list") {
            let failure = recorded(made);
            let theirs = made["stages"].as_object().expect("stages");
            let ours = stages(host, &failure);
            assert_eq!(ours.len(), theirs.len(), "{made}");
            for stage in &ours {
                let hop = ["device", "relay", "tunnel", "server"];
                let hop = hop.into_iter().find(|hop| label(hop) == stage.name);
                let theirs = theirs[hop.expect(&stage.name)].as_str();
                let same = match stage.mark {
                    Mark::Works => "ok",
                    Mark::Unchecked => "unchecked",
                    Mark::Failed => "failed",
                    // Two that the web app shows as failed, and where nobody saw a failure.
                    Mark::Probably => {
                        assert!(made["hop"].is_null(), "{made}");
                        "failed"
                    }
                    Mark::Waits => {
                        assert_eq!(made["cause"], "approval_pending");
                        "failed"
                    }
                };
                assert_eq!(theirs, Some(same), "{made}");
            }
            let stop = failure.stop;
            let answered = matches!(stop.class, Class::Permission | Class::Other);
            match (stop.cause, stop.hop) {
                // Other than there on purpose, as the headline of the first is.
                (None, Some(Hop::Service)) if answered => {
                    assert_eq!(steps(host, &failure), service_error());
                    continue;
                }
                (None, Some(Hop::Device)) if stop.class == Class::Authentication => continue,
                // "unknown" is no cause here: what is said of its place helps more.
                (None, _) if made["cause"] == "unknown" => continue,
                _ => {}
            }
            let theirs = made["steps"].as_array().expect("steps").iter();
            let theirs: Vec<String> =
                { theirs.map(|step| in_our_words(step.as_str().expect("words"))) }.collect();
            assert_eq!(steps(host, &failure), theirs, "{made}");
            compared += 1;
        }
        assert!(compared > 150, "{compared}");
    }

    fn asleep() -> Failure {
        let stop = Stop::at(Hop::Tunnel).cause(Cause::TunnelDown).status(530);
        Failure {
            via: Via::Connect,
            trace: Some("4bf92f3577b34da6a3ce929d0e0e4736".to_owned()),
            ..Failure::new(
                "Relay could not reach the environment endpoint (endpoint_request_failed).",
                stop,
            )
        }
    }

    #[test]
    fn what_is_copied_is_laid_out_as_upstreams() {
        let upstream = upstream();
        let theirs = upstream["copied"].as_str().expect("a text");
        // The guide is talia's own.
        let (theirs, guide) = theirs.split_once("More info: ").expect("its last line");
        assert!(guide.ends_with("#the-hosts-tunnel-is-offline"), "{guide}");
        let theirs = in_our_words(theirs).replace("1.2.3", APP_VERSION);
        let theirs = format!("{theirs}More info: {}", Section::Tunnel.address());
        let around = Around {
            attempt: Some(2),
            retry_at: Some(1_767_323_045_000),
            server: Some("1.2.2".to_owned()),
        };
        assert_eq!(copied("Workshop", &asleep(), &around), theirs);
        let shown = facts(&asleep(), &around);
        assert!(shown.iter().all(|(name, _)| *name != "Next retry"));
    }

    #[test]
    fn it_leads_to_the_part_of_the_guide_that_upstream_leads_to() {
        let upstream = upstream();
        let mut compared = 0;
        for made in upstream["headlines"].as_array().expect("a list") {
            let failure = recorded(made);
            let stop = failure.stop;
            let ours = section(&failure);
            let answered = matches!(stop.class, Class::Permission | Class::Other);
            // Other than there on purpose, as their steps are.
            let other = match (stop.cause, stop.hop) {
                (None, Some(Hop::Service)) if answered => Some(Section::Service),
                (None, Some(Hop::Device)) if stop.class == Class::Authentication => {
                    Some(Section::SignIn)
                }
                (None, _) if made["cause"] == "unknown" => continue,
                _ => None,
            };
            if other.is_some() && ours.is_some() {
                assert_eq!(ours, other, "{made}");
                continue;
            }
            assert_eq!(ours.map(upstreams), made["more"].as_str(), "{made}");
            compared += 1;
        }
        assert!(compared > 150, "{compared}");
    }

    #[test]
    fn a_place_that_nobody_named_is_a_guess() {
        let mut failure = Failure::new("No answer.", Stop::UNREACHABLE);
        let marks = |failure: &Failure| -> Vec<Mark> {
            let stages = stages("Workshop", failure).into_iter();
            stages.map(|one| one.mark).collect()
        };
        assert_eq!(marks(&failure), [Mark::Unchecked, Mark::Probably]);
        failure.via = Via::Connect;
        let guess = [
            Mark::Unchecked,
            Mark::Unchecked,
            Mark::Probably,
            Mark::Unchecked,
        ];
        assert_eq!(marks(&failure), guess);
        let text = copied("Workshop", &failure, &Around::default());
        assert!(text.contains("Workshop tunnel: probably failed"), "{text}");
        assert!(!text.contains("FAILED"), "{text}");
    }

    /// Every one is made up. None of them, and no part of one, may stand in what is copied.
    #[test]
    fn no_secret_is_in_what_is_copied() {
        const SECRETS: &[(&str, &[&str])] = &[
            ("It shows code K7QX-29MD.", &["K7QX", "29MD"]),
            ("Used ABCD2345EFGH already", &["ABCD2345EFGH"]),
            ("Used ABCDEFGHJKLM already", &["ABCDEFGHJKLM"]),
            ("Bearer hunter2 was refused", &["hunter2"]),
            ("authorization: DPoP short", &["short"]),
            (
                "at wss://keeper:hunter2@tower.example.test:8443/ws?wsTicket=tick1#frag cannot be reached",
                &["keeper", "hunter2", "tick1", "frag", "wsTicket"],
            ),
            (
                "(https://tower.example.test/pair#token=ABCD2345EFGH).",
                &["ABCD", "token"],
            ),
            ("/pair?token=abc", &["abc"]),
            ("token=abc123", &["abc123"]),
            (r#"{"token":"abc","email":"x"}"#, &["abc"]),
            (
                "signed in as keeper@example.test,",
                &["keeper", "example.test"],
            ),
            ("mailto:keeper@example.test", &["keeper"]),
            (
                "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJrZWVwZXIifQ.c2lnbmF0dXJlLW9mLWl0",
                &["eyJ", "c2lnb"],
            ),
            ("secret sk-made-0123456789abcdef", &["0123456789"]),
            ("key 3f9a1c7e5b2d4f6081a3", &["3f9a"]),
            ("id 0f8fad5b-d9cb-469f-a165-70867728950e", &["0f8fad5b"]),
            ("short aB3dE5gH7j", &["aB3"]),
            ("No such file /home/keeper/.talia/key", &["keeper"]),
            (r"No such file C:\Users\keeper\key", &["keeper"]),
        ];
        for (words, secrets) in SECRETS {
            let mut failure = asleep();
            failure.words = (*words).to_owned();
            let around = Around {
                server: Some((*words).to_owned()),
                ..Around::default()
            };
            let text = copied("Workshop", &failure, &around);
            for secret in *secrets {
                assert!(!text.contains(secret), "{secret} of {words} in {text}");
            }
            // On the screen it is whole.
            assert!(facts(&failure, &around).contains(&("Error", (*words).to_owned())));
        }
        // Its code, however that looks and wherever it stands, and what another program wrote.
        let mut failure = asleep();
        failure.stop = Stop::at(Hop::Machine).cause(Cause::ApprovalPending);
        failure.code = Some(Code::new("blue door"));
        failure.words = "Approve this device. It shows blue door.".to_owned();
        assert!(steps("Workshop", &failure)[0].contains("blue door"));
        let text = copied("Workshop", &failure, &Around::default());
        assert!(!text.contains("blue") && !text.contains("door"), "{text}");
        failure.foreign = true;
        failure.words = "my cat is called Tom".to_owned();
        let text = copied("keeper@example.test's laptop", &failure, &Around::default());
        assert!(!text.contains("Tom") && !text.contains("keeper"), "{text}");
    }

    #[test]
    fn a_trace_id_is_copied_only_where_it_looks_like_one() {
        let long = "a".repeat(65);
        for odd in ["keeper@example.test", "my cat Tom", "K7QX-29MD", "", &long] {
            let mut failure = asleep();
            failure.trace = Some(odd.to_owned());
            let text = copied("Workshop", &failure, &Around::default());
            assert!(!text.contains("Trace ID"), "{text}");
        }
        let text = copied("Workshop", &asleep(), &Around::default());
        let trace = "Trace ID: 4bf92f3577b34da6a3ce929d0e0e4736";
        assert!(text.lines().any(|line| line == trace), "{text}");
    }

    #[test]
    fn what_helps_to_find_the_fault_stays() {
        for kept in [
            "Relay could not reach the environment endpoint (endpoint_request_failed).",
            "https://tower.example.test:8443 cannot be reached: Connection refused (os error 111)",
            "http://192.0.2.7:3773 cannot be reached: No route to host (os error 113)",
            "The server answered with 502 Bad Gateway.",
            "connect ECONNREFUSED 192.0.2.7:3773",
            "Clocks differ. Hint: Check that automatic date and time is enabled on both devices, then try again.",
            "HTTP/1.1 is not spoken there. What now?",
        ] {
            assert_eq!(clean(kept, None), kept);
        }
        assert_eq!(
            clean("wss://tower.example.test/ws?wsTicket=1: refused", None),
            "wss://tower.example.test refused"
        );
        assert!(clean(&"word ".repeat(400), None).chars().count() <= LONGEST + 1);
    }

    #[test]
    fn the_line_under_the_headline_is_what_to_try_first() {
        assert_eq!(
            advice("Workshop", &asleep(), false),
            "Make sure Workshop is awake and talia is running on it."
        );
        let other = Failure::from("Another server answers at this address now.");
        assert_eq!(
            advice("Workshop", &other, false),
            "Make sure talia is running on Workshop."
        );
        assert_eq!(advice("Workshop", &other, true), other.words);
    }

    #[test]
    fn what_to_try_does_not_say_the_headline_again() {
        let ended = |cause, via| Failure {
            via,
            ..Failure::new(
                "The words of it.",
                Stop::at(Hop::Machine)
                    .class(Class::Authentication)
                    .cause(cause),
            )
        };
        let pair = "Pair it again with a new pairing link from Workshop.";
        for (cause, via, says) in [
            (
                Cause::SessionExpired,
                Via::Connect,
                "Retry, or sign out of Talia Connect and sign in again.",
            ),
            (
                Cause::SessionRevoked,
                Via::Connect,
                "Retry, or approve this device again on Workshop.",
            ),
            (Cause::SessionExpired, Via::Direct, pair),
            (Cause::SessionRevoked, Via::Direct, pair),
        ] {
            let failure = ended(cause, via);
            assert_eq!(to_try("Workshop", &failure), [says]);
            assert_eq!(advice("Workshop", &failure, true), says);
        }
    }
}
