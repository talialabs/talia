//! A thread of a linked machine that this app is not connected to, read through the shown
//! server (`client-runtime/src/linkedThread.ts`): what is asked, what is said when it cannot be
//! read, and the names under which it is drawn.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::thread::{Item, Kind, RunStatus, RunTimes, ThreadView};
use crate::time::Millis;
use crate::{Call, Follow, Refusal};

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
    });
    Follow::always(SUBSCRIBE, payload)
}

#[must_use]
pub fn history(machine: &str, thread: &str, cursor: &str) -> Call {
    let payload = json!({"environmentId": machine, "threadId": thread, "cursor": cursor});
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
    format!("linked~{machine}~{thread}~")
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
            "" => format!("{via} may need an update before it can read linked threads."),
            message => said(message),
        };
        return Failure {
            title: format!("Could not read this thread through {via}"),
            detail,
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
        title,
        detail,
        retryable: unreachable,
        unreachable,
    }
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
