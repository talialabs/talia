//! A thread of a linked machine that this app is not connected to, read through the shown
//! server (`client-runtime/src/linkedThread.ts`): what is asked, what is said when it cannot be
//! read, and the names under which it is drawn.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::connect::{DeviceKey, pair_by_address_blocking};
use crate::pairing::Pairing;
use crate::thread::{Item, Kind, RunStatus, RunTimes, ThreadView};
use crate::time::Millis;
use crate::unloaded::Unloaded;
use crate::{Call, Follow, Refusal, Session, http};

pub const SUBSCRIBE: &str = "peerLinks.subscribeThread";
/// The `_tag` of a read that the server could not do over its link.
pub const NOT_READ: &str = "PeerLinkThreadReadError";
/// How long a machine that did not answer is left before it is asked again
/// (`LINKED_THREAD_RETRY_MS`).
pub const RETRY_AFTER: Millis = 15_000;

/// The thread's stream, passed on by the server item by item.
#[must_use]
pub fn follow(machine: &str, thread: &str) -> Follow {
    let payload = json!({
        "environmentId": machine, "threadId": thread, "acceptTextDeltas": true,
        // As a thread of a connected machine is asked for.
        "acceptCompactTurnItems": true, "acceptCompactItemBodies": true,
    });
    Follow::always(SUBSCRIBE, payload)
}

#[must_use]
pub fn history(machine: &str, thread: &str, cursor: &str) -> Call {
    let payload = json!({
        "environmentId": machine, "threadId": thread, "cursor": cursor,
        // talia's own: T3 Code's server does not look at it, and sends the page whole.
        "acceptCompactItemBodies": true,
    });
    Call::read("peerLinks.threadHistoryPage", payload)
}

/// One item whole.
#[must_use]
pub fn item(machine: &str, thread: &str, item: &str) -> Call {
    let payload = json!({"environmentId": machine, "threadId": thread, "itemId": item});
    Call::read("peerLinks.threadItem", payload)
}

/// What the ids of its rows begin with. Machine and thread are in every one, so that nothing of
/// it is taken for something of a thread here that has the same id.
#[must_use]
pub fn prefix(machine: &str, thread: &str) -> String {
    // The lengths keep two pairs apart whatever their ids hold.
    let lengths = (machine.len(), thread.len());
    format!("linked~{}.{}~{machine}~{thread}~", lengths.0, lengths.1)
}

/// Why it cannot be read (`linkedThreadFailure`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub title: String,
    pub detail: String,
    /// Reading again can succeed without the user changing something first.
    pub retryable: bool,
    /// The machine was only out of reach: it is asked again after a while.
    pub unreachable: bool,
}

/// `via` is what the shown server is called, `label` the machine the thread is on; the server's
/// own name of it wins where it has one.
#[must_use]
pub fn failure(refusal: &Refusal, via: &str, label: &str) -> Failure {
    let error: Value = serde_json::from_str(&refusal.text).unwrap_or(Value::Null);
    if refusal.tag != NOT_READ {
        // A server from before this read answers with an unknown method.
        let message = error["message"].as_str().unwrap_or(&refusal.text);
        let detail = match message {
            "" => too_old(via),
            message => said(message),
        };
        return Failure {
            title: format!("Could not read this thread through {via}"),
            detail: capital(detail),
            retryable: true,
            unreachable: false,
        };
    }
    let message = said(error["message"].as_str().unwrap_or_default());
    let label = error["label"].as_str().unwrap_or(label);
    let reason = error["reason"].as_str().unwrap_or_default();
    let unreachable = reason == "unreachable";
    let (title, detail) = match reason {
        "disabled" => (
            format!("Linked environments is off on {via}"),
            match message.is_empty() {
                true => format!(
                    "Turn it on in {via}'s Settings → Labs to read threads on the machines it \
                     links to."
                ),
                false => message,
            },
        ),
        "unknown_link" => (
            format!("{via} is no longer linked to {label}"),
            format!(
                "Link it again in {via}'s Settings → Connections to read its threads from here."
            ),
        ),
        "expired" => (
            format!("The link from {via} to {label} expired"),
            format!("Link it again in {via}'s Settings → Connections with a new pairing code."),
        ),
        "rejected" => (format!("{label} refused the read"), message),
        "thread_not_found" => return gone(label),
        "incompatible" => (format!("{label} needs an update"), message),
        _ => (format!("{label} is not answering {via}"), message),
    };
    Failure {
        title: capital(title),
        detail: capital(detail),
        retryable: unreachable,
        unreachable,
    }
}

/// Why an item or a page of it did not come, and whether a second try can help.
#[must_use]
pub fn unloaded(refusal: &Refusal, via: &str, label: &str) -> Unloaded {
    if refusal.tag == NOT_READ {
        return Unloaded {
            why: item_failure(refusal, via, label),
            again: failure(refusal, via, label).retryable,
        };
    }
    let error: Value = serde_json::from_str(&refusal.text).unwrap_or(Value::Null);
    let message = error["message"].as_str().unwrap_or(&refusal.text);
    // A server from before the method: it has to be updated first.
    if message.is_empty() || message.starts_with(UNKNOWN) {
        return Unloaded::for_good(&capital(too_old(via)));
    }
    Unloaded {
        why: item_failure(refusal, via, label),
        ..Unloaded::of(refusal)
    }
}

/// What a server says of a method that it does not have.
const UNKNOWN: &str = "Unknown request tag";

fn too_old(via: &str) -> String {
    format!("{via} may need an update before it can read linked threads.")
}

/// What the server says is a sentence that has the reason; where it says nothing, the detail is
/// only what to do about the title.
fn item_failure(refusal: &Refusal, via: &str, label: &str) -> String {
    let failure = failure(refusal, via, label);
    let error: Value = serde_json::from_str(&refusal.text).unwrap_or(Value::Null);
    let told = match error["reason"].as_str() {
        Some("unknown_link" | "expired" | "thread_not_found") => false,
        _ => {
            refusal.tag != NOT_READ || error["message"].as_str().is_some_and(|one| !one.is_empty())
        }
    };
    match (told, failure.detail.is_empty()) {
        (true, false) => failure.detail,
        (false, false) => format!("{}. {}", failure.title, failure.detail),
        (_, true) => failure.title,
    }
}

/// A shown server without a name is "this machine" or "this server", also where a sentence starts
/// with it.
fn capital(words: String) -> String {
    for nameless in ["machine", "server"] {
        if let Some(rest) = words.strip_prefix(&format!("this {nameless}")) {
            return format!("This {nameless}{rest}");
        }
    }
    words
}

/// The thread is not on its machine any more.
#[must_use]
pub fn gone(label: &str) -> Failure {
    Failure {
        title: format!("This thread is no longer on {label}"),
        detail: "It may have been deleted there.".to_owned(),
        retryable: false,
        unreachable: false,
    }
}

fn said(words: &str) -> String {
    words.replace("T3 Code", "talia")
}

/// The thread's own title once known, else the one it was opened with, else where it is
/// (`linkedThreadTitle`).
#[must_use]
pub fn title(own: &str, given: Option<&str>, label: &str) -> String {
    let own = Some(own).filter(|own| !own.trim().is_empty());
    match own.or(given).map(str::trim).filter(|one| !one.is_empty()) {
        Some(title) => title.to_owned(),
        None => format!("Thread on {label}"),
    }
}

/// Whether it has work under way, for the note where a message field would be.
#[must_use]
pub fn working(view: &ThreadView) -> bool {
    let mut runs = view.runs.iter();
    runs.any(|run| matches!(run.status, RunStatus::Running | RunStatus::Held))
}

/// Items as they were renamed, so that one that did not change stays the same `Arc`.
pub type Renamed = HashMap<String, (Arc<Item>, Arc<Item>)>;

/// The thread as it is drawn: every id has `prefix` before it, and nothing of it is a file or a
/// picture that would be asked for.
#[must_use]
pub fn renamed(view: &ThreadView, prefix: &str, kept: &mut Renamed) -> ThreadView {
    let mut now = Renamed::with_capacity(view.items.len());
    let items = view.items.iter().map(|item| {
        let held = kept.get(&item.id).filter(|held| Arc::ptr_eq(&held.0, item));
        let drawn = match held {
            Some(held) => Arc::clone(&held.1),
            None => Arc::new(foreign(item, prefix)),
        };
        now.insert(item.id.clone(), (Arc::clone(item), Arc::clone(&drawn)));
        drawn
    });
    let items: Vec<Arc<Item>> = items.collect();
    *kept = now;
    let runs = view.runs.iter().map(|run| RunTimes {
        id: format!("{prefix}{}", run.id),
        ..run.clone()
    });
    let turns = view.turns.iter().map(|turn| {
        let mut turn = turn.clone();
        turn.run = format!("{prefix}{}", turn.run);
        turn
    });
    ThreadView {
        items: items.into(),
        runs: runs.collect(),
        turns: turns.collect(),
        // Nothing is sent from here.
        continuation: None,
        ..view.clone()
    }
}

fn foreign(item: &Item, prefix: &str) -> Item {
    let mut drawn = item.clone();
    drawn.id = format!("{prefix}{}", item.id);
    drawn.run = item.run.as_ref().map(|run| format!("{prefix}{run}"));
    match &mut drawn.kind {
        Kind::Tool(tool) => {
            tool.pictures = 0;
            tool.viewed = None;
        }
        // The button under an error would open its address from here.
        Kind::Error(failed) => failed.verify = failed.verify.take().filter(|url| opens_here(url)),
        _ => {}
    }
    drawn
}

/// Whether a link of its words may be opened in the browser here: an address of the web that
/// does not name a machine's own self, which would be this one instead of the thread's.
#[must_use]
pub fn opens_here(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = host.rsplit('@').next().unwrap_or_default();
    let host = match host.strip_prefix('[') {
        Some(six) => six.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    !(host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host == "::1"
        || host == "::"
        || host.starts_with("127.")
        || host == "0.0.0.0")
}

/// Asks the shown server for a way to pair this app with the thread's machine.
pub const PAIR: &str = "peerLinks.pairClient";

#[must_use]
pub fn pair(machine: &str) -> Call {
    Call::change(PAIR, json!({"environmentId": machine}))
}

/// What the server answers [`PAIR`] with: the addresses it reaches the machine at, and a
/// one-time code where its link may hand one out.
#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub label: String,
    pub urls: Vec<String>,
    pub credential: Option<String>,
    /// The client left out the addresses and the code ([`crate::client::Event::OfferWithheld`]).
    pub withheld: bool,
}

/// The answer to [`PAIR`] as one from which nothing can be taken: a server gives such a one too, where
/// it may not hand on a code. [`crate::client::Event::OfferWithheld`] says that it is not the
/// server's own.
pub(crate) fn withhold(answer: &Value) -> Value {
    json!({
        "type": "unsupported",
        "environmentId": answer["environmentId"],
        "label": answer["label"],
        "urls": [],
        "reason": "refused",
    })
}

impl Offer {
    #[must_use]
    pub fn of(answer: &Value) -> Option<Self> {
        let credential = match answer["type"].as_str()? {
            "credential" => Some(answer["credential"].as_str()?.to_owned()),
            "unsupported" => None,
            _ => return None,
        };
        let urls = answer["urls"].as_array()?.iter();
        Some(Self {
            label: answer["label"].as_str()?.to_owned(),
            urls: urls.filter_map(Value::as_str).map(str::to_owned).collect(),
            credential,
            withheld: false,
        })
    }
}

/// How long an address may take to say who it is, as in the web app.
const PROBE: Duration = Duration::from_secs(6);

/// How an attempt to pair ended.
pub enum Dialled {
    Paired(Box<Session>),
    Unreachable,
    /// The person pairs with a code of their own; the address that answered, where one did.
    Code(Option<String>),
    /// The same, as nothing that the server offered counts over the way in use. Nobody was asked.
    Withheld,
}

/// The origin an address of a server has.
fn origin(address: &str) -> Option<String> {
    let origin = url::Url::parse(address)
        .ok()?
        .origin()
        .ascii_serialization();
    match origin.split_once("://")? {
        ("ws", rest) => Some(format!("http://{rest}")),
        ("wss", rest) => Some(format!("https://{rest}")),
        ("http" | "https", _) => Some(origin),
        _ => None,
    }
}

/// `connectLinkedEnvironment`: the first address, in the server's order, that answers as that
/// machine is paired with. Without an offer the person pairs by hand. Waits for the machines: not
/// for the thread that draws.
#[must_use]
pub fn dial_blocking(offer: Option<&Offer>, machine: &str, device: Option<&DeviceKey>) -> Dialled {
    let Some(offer) = offer else {
        return Dialled::Code(None);
    };
    if offer.withheld {
        return Dialled::Withheld;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        return Dialled::Code(None);
    };
    let origins: Vec<String> = offer.urls.iter().filter_map(|url| origin(url)).collect();
    let host = runtime.block_on(async {
        // Asked together, taken in the order given.
        let probes: Vec<_> = (origins.iter())
            .map(|origin| {
                let (origin, machine) = (origin.clone(), machine.to_owned());
                tokio::spawn(async move {
                    let asked = http::environment(&origin);
                    let found = tokio::time::timeout(PROBE, asked).await.ok()?.ok()?;
                    (found.environment_id == machine).then_some(origin)
                })
            })
            .collect();
        for probe in probes {
            if let Ok(Some(host)) = probe.await {
                return Some(host);
            }
        }
        None
    });
    // Dropping the runtime would wait for a name lookup that is still under way.
    runtime.shutdown_background();
    let Some(code) = &offer.credential else {
        return Dialled::Code(host.or_else(|| origins.first().cloned()));
    };
    let Some(host) = host else {
        return Dialled::Unreachable;
    };
    let pairing = Pairing {
        origin: host.clone(),
        code: code.clone(),
    };
    match pair_by_address_blocking(&pairing, Some(machine), device) {
        Ok(session) => Dialled::Paired(Box::new(session)),
        Err(_) => Dialled::Code(Some(host)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(reason: &str, message: &str) -> Refusal {
        let text = json!({
            "_tag": NOT_READ, "reason": reason, "label": "Attic", "message": message,
        });
        Refusal {
            tag: NOT_READ.to_owned(),
            text: text.to_string(),
        }
    }

    #[test]
    fn each_reason_has_the_web_apps_words() {
        let said = |reason| failure(&refusal(reason, "Said by the server."), "Desk", "?");
        assert_eq!(
            said("unknown_link").title,
            "Desk is no longer linked to Attic"
        );
        assert_eq!(said("expired").title, "The link from Desk to Attic expired");
        assert_eq!(said("rejected").detail, "Said by the server.");
        assert_eq!(said("thread_not_found"), gone("Attic"));
        assert_eq!(said("incompatible").title, "Attic needs an update");
        assert_eq!(said("disabled").title, "Linked environments is off on Desk");
        let away = said("unreachable");
        assert_eq!(away.title, "Attic is not answering Desk");
        assert!(away.retryable && away.unreachable);
        assert!(!said("expired").retryable);
    }

    #[test]
    fn an_item_that_does_not_come_says_the_reason_that_is_known() {
        let said = |refusal: &Refusal| item_failure(refusal, "Desk", "Attic");
        let denied = Refusal {
            tag: "EnvironmentAuthorizationError".to_owned(),
            text: "access:read is required".to_owned(),
        };
        assert_eq!(said(&denied), "access:read is required");
        // The server's own sentences (`relay.rs` of `talia-peers`).
        for (reason, message) in [
            ("unreachable", "Attic did not answer."),
            (
                "rejected",
                "Attic refused the read. Its link may have been revoked there; link it again.",
            ),
            ("disabled", "Linked environments is off."),
        ] {
            assert_eq!(said(&refusal(reason, message)), message);
        }
        assert_eq!(
            said(&refusal("expired", "The link expired.")),
            "The link from Desk to Attic expired. Link it again in Desk's Settings → Connections \
             with a new pairing code."
        );
        assert_eq!(
            said(&refusal("thread_not_found", "It is gone.")),
            "This thread is no longer on Attic. It may have been deleted there."
        );
        assert_eq!(
            said(&refusal("unreachable", "")),
            "Attic is not answering Desk"
        );
    }

    #[test]
    fn an_item_is_asked_for_again_only_where_that_can_help() {
        let again = |refusal: &Refusal| unloaded(refusal, "this server", "Attic").again;
        assert!(again(&refusal("unreachable", "Attic did not answer.")));
        for reason in [
            "rejected",
            "expired",
            "disabled",
            "unknown_link",
            "thread_not_found",
            "incompatible",
        ] {
            assert!(!again(&refusal(reason, "Words.")), "{reason}");
        }
        let own = |tag: &str, text: &str| Refusal {
            tag: tag.to_owned(),
            text: text.to_owned(),
        };
        assert!(again(&own(crate::NOT_REACHED, "The connection broke.")));
        assert!(!again(&own("EnvironmentAuthorizationError", "Not yours.")));
        for text in ["", "Unknown request tag: peerLinks.threadItem"] {
            assert_eq!(
                unloaded(&own("", text), "this server", "Attic"),
                Unloaded::for_good(
                    "This server may need an update before it can read linked threads."
                )
            );
        }
    }

    #[test]
    fn an_address_that_does_not_answer_is_said_so() {
        let answer = json!({"type": "credential", "environmentId": "attic", "label": "Attic",
            "urls": ["ws://127.0.0.1:1/ws"], "credential": "ABCDEFGH2345",
            "expiresAt": "2026-12-21T12:00:00.000Z"});
        let mut offer = Offer::of(&answer).unwrap();
        assert!(matches!(
            dial_blocking(Some(&offer), "attic", None),
            Dialled::Unreachable
        ));
        offer.credential = None;
        assert!(matches!(
            dial_blocking(Some(&offer), "attic", None),
            Dialled::Code(Some(host)) if host == "http://127.0.0.1:1"
        ));
    }

    #[test]
    fn a_server_without_the_read_is_named() {
        let refused = Refusal {
            tag: String::new(),
            text: String::new(),
        };
        let failure = failure(&refused, "Desk", "Attic");
        assert_eq!(failure.title, "Could not read this thread through Desk");
        assert_eq!(
            failure.detail,
            "Desk may need an update before it can read linked threads."
        );
        assert!(failure.retryable && !failure.unreachable);
    }

    #[test]
    fn only_addresses_of_the_web_open() {
        assert!(opens_here("https://example.com/a"));
        assert!(opens_here("http://user@build.example:8080/x"));
        for url in [
            "http://localhost:3000",
            "http://127.0.0.1/a",
            "https://[::1]:8443/",
            "http://0.0.0.0:5173",
            "file:///etc/hosts",
            "src/main.rs",
            "t3-thread://v2/a/b",
        ] {
            assert!(!opens_here(url), "{url}");
        }
    }

    #[test]
    fn a_title_falls_back_to_where_the_thread_is() {
        assert_eq!(title("Own", Some("Given"), "Attic"), "Own");
        assert_eq!(title(" ", Some("Given"), "Attic"), "Given");
        assert_eq!(title("", None, "Attic"), "Thread on Attic");
    }
}
