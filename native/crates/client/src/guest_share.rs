//! Showing one thread to a guest: who may make the link, what the server says of the share, and
//! what is sent (`GuestShareControls.tsx`, `guestShareAvailability.ts`,
//! `packages/contracts/src/guestShare.ts`).
//!
//! Whoever has the link sees the thread. It is a [`Secret`] from the server's answer on, and the
//! server says it only once: the share that a thread carries does not have it.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::access::{Secret, WRITE};
use crate::client::Call;
use crate::details_card;
use crate::time::{self, Millis};

/// The switch in Settings > Labs.
pub const SETTING: &str = "guestSharingEnabled";
/// What making a link takes beside [`WRITE`]: to see the thread.
const READ: &str = "orchestration:read";

/// "Share with guest" stands in a thread's menu: the session may make the link, the switch is on,
/// and no policy of the machine turns Talia Connect off (`canShareWithGuestAtom`). A session that is
/// not known yet may not.
#[must_use]
pub fn offered(config: &Value, session: Option<&Value>) -> bool {
    let may = |scope| session.is_some_and(|session| details_card::may(session, scope));
    may(WRITE)
        && may(READ)
        && config["settings"][SETTING] == true
        && config["managedPolicy"]["limits"]["connect"] != json!(false)
}

/// The share of a thread, as its record carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    pub id: String,
    pub expires: Option<Millis>,
    /// Who opened the link.
    pub guest: Option<String>,
    /// The messages nobody has answered, the oldest first.
    pub waiting: Arc<[Waiting]>,
}

/// A guest's message that waits for "Send" or "Dismiss".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub id: String,
    pub text: String,
    /// As the server stores them.
    pub attachments: Vec<Value>,
}

impl Share {
    /// None where the thread is not shared.
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        let messages = value["messages"].as_array();
        let waiting = { messages.into_iter().flatten() }
            .filter(|message| message["status"] == "pending")
            .filter_map(|message| {
                Some(Waiting {
                    id: message["id"].as_str()?.to_owned(),
                    text: message["text"].as_str().unwrap_or_default().to_owned(),
                    attachments: { message["attachments"].as_array() }
                        .cloned()
                        .unwrap_or_default(),
                })
            });
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            expires: value["expiresAt"].as_str().and_then(time::millis),
            guest: value["guestName"].as_str().map(str::to_owned),
            waiting: waiting.collect(),
        })
    }

    /// The share stays on the thread after that, until somebody ends it.
    #[must_use]
    pub fn expired(&self, now: Millis) -> bool {
        self.expires.is_some_and(|at| at <= now)
    }

    /// What the mark over the thread says.
    #[must_use]
    pub fn said(&self, now: Millis) -> String {
        if self.expired(now) {
            return "Guest link expired".to_owned();
        }
        match &self.guest {
            Some(name) => format!("{name} is a guest"),
            None => "Guest link active".to_owned(),
        }
    }

    /// Whose the messages are.
    #[must_use]
    pub fn from(&self) -> &str {
        self.guest.as_deref().unwrap_or("Guest")
    }
}

/// "1 guest message waiting".
#[must_use]
pub fn waiting_words(count: usize) -> String {
    match count {
        1 => "1 guest message waiting".to_owned(),
        count => format!("{count} guest messages waiting"),
    }
}

/// Makes a link. It is sent once: a second one would end the first.
#[must_use]
pub fn create(thread: &str) -> Call {
    Call::change("guestShare.create", json!({"threadId": thread}))
}

/// The link of the answer to [`create`].
#[must_use]
pub fn link(answer: &Value) -> Option<Secret> {
    { answer["url"].as_str() }
        .filter(|url| !url.is_empty())
        .map(Secret::new)
}

/// "Stop sharing".
#[must_use]
pub fn close(command: &str, thread: &str) -> Value {
    json!({"type": "thread.guest-share.close", "commandId": command, "threadId": thread})
}

/// "Dismiss".
#[must_use]
pub fn dismiss(command: &str, thread: &str, message: &str) -> Value {
    json!({
        "type": "thread.guest-message.dismiss",
        "commandId": command,
        "threadId": thread,
        "guestMessageId": message,
    })
}

/// "Send": the server takes words and files from the guest's message, whatever stands here.
#[must_use]
pub fn send(command: &str, thread: &str, message: &str) -> Value {
    json!({
        "type": "message.dispatch",
        "commandId": command,
        "threadId": thread,
        "messageId": command,
        "guestMessageId": message,
        "text": "",
        "attachments": [],
        "dispatchMode": {"type": "queue_after_active"},
        "createdBy": "user",
        "creationSource": "web",
    })
}

#[cfg(test)]
mod tests {
    use talia_contracts_rpc::OrchestrationV2Command as Command;

    use super::*;

    fn session(permissions: &[&str]) -> Value {
        json!({"authenticated": true, "permissions": permissions})
    }

    /// What the web app's own functions say (`tests/upstream/guest_share.mjs`).
    fn recorded() -> Value {
        let text = include_str!("../tests/upstream/expected/guest_share.json");
        serde_json::from_str(text).expect("the recorded answers")
    }

    #[test]
    fn it_is_offered_and_answered_as_by_the_web_app() {
        let recorded = recorded();
        let cases = recorded["offered"].as_array().expect("cases");
        assert_eq!(cases.len(), 28);
        for case in cases {
            let session = match case["permitted"] == true {
                true => session(&[WRITE, READ]),
                false => session(&[READ]),
            };
            let here = offered(&case["config"], Some(&session));
            assert_eq!(json!(here), case["offered"], "{case}");
        }
        let (command, thread, message) = ("command:1", "thread:1", "guest-message:1");
        assert_eq!(close(command, thread), recorded["close"]);
        assert_eq!(send(command, thread, message), recorded["send"]);
        assert_eq!(dismiss(command, thread, message), recorded["dismiss"]);
    }

    #[test]
    fn a_link_is_offered_where_the_session_the_switch_and_the_policy_allow_it() {
        let on = json!({"settings": {"guestSharingEnabled": true}});
        let may = session(&[WRITE, READ]);
        assert!(offered(&on, Some(&may)));
        // Nobody knows yet what the session may do.
        assert!(!offered(&on, None));
        for less in [vec![WRITE], vec![READ, details_card::OPERATE], vec![]] {
            assert!(!offered(&on, Some(&session(&less))), "{less:?}");
        }
        for off in [
            json!({}),
            json!({"settings": {"guestSharingEnabled": false}}),
        ] {
            assert!(!offered(&off, Some(&may)), "{off}");
        }
        let mut managed = on.clone();
        managed["managedPolicy"] = json!({"limits": {"connect": false}});
        assert!(!offered(&managed, Some(&may)));
        managed["managedPolicy"] = json!({"limits": {"linkedEnvironments": false}});
        assert!(offered(&managed, Some(&may)));
    }

    #[test]
    fn a_share_says_how_it_is() {
        let mut value = json!({
            "id": "share-1", "host": "talia.example.org",
            "createdAt": "2026-12-20T12:00:00.000Z", "expiresAt": "2026-12-21T12:00:00.000Z",
            "guestName": null,
            "messages": [
                {"id": "m1", "text": "Sent", "status": "sent", "submittedAt": "2026-12-20T12:01:00.000Z"},
                {"id": "m2", "text": "Waits", "status": "pending", "submittedAt": "2026-12-20T12:02:00.000Z"},
                {"id": "m3", "text": "No", "status": "dismissed", "submittedAt": "2026-12-20T12:03:00.000Z"},
                // A word of a later server is not one that waits.
                {"id": "m4", "text": "", "status": "later", "submittedAt": "2026-12-20T12:04:00.000Z"},
            ],
        });
        let end = time::millis("2026-12-21T12:00:00.000Z").expect("a time");
        let share = Share::read(&value).expect("a share");
        let waiting: Vec<&str> = share.waiting.iter().map(|one| one.id.as_str()).collect();
        assert_eq!(waiting, ["m2"]);
        assert_eq!(
            (share.said(end - 1).as_str(), share.from()),
            ("Guest link active", "Guest")
        );
        assert_eq!(share.said(end), "Guest link expired");
        value["guestName"] = json!("Ada");
        let share = Share::read(&value).expect("a share");
        assert_eq!(
            (share.said(end - 1).as_str(), share.from()),
            ("Ada is a guest", "Ada")
        );
        assert_eq!(Share::read(&Value::Null), None);
        assert_eq!(waiting_words(1), "1 guest message waiting");
        assert_eq!(waiting_words(2), "2 guest messages waiting");
    }

    #[test]
    fn the_link_is_not_in_what_is_printed() {
        let answer = json!({"url": "https://talia.example.org/guest#share-1.signature"});
        let link = link(&answer).expect("a link");
        assert_eq!(link.reveal(), answer["url"]);
        assert!(!format!("{link:?}").contains("signature"));
        for none in [
            json!({}),
            json!({"url": ""}),
            json!({"url": 3}),
            Value::Null,
        ] {
            assert_eq!(super::link(&none), None, "{none}");
        }
    }

    #[test]
    fn the_contract_reads_what_is_sent() {
        for sent in [
            close("command:1", "thread:1"),
            dismiss("command:2", "thread:1", "m1"),
            send("command:3", "thread:1", "m1"),
        ] {
            serde_json::from_value::<Command>(sent.clone())
                .unwrap_or_else(|error| panic!("{sent}: {error}"));
        }
        let call = create("thread:1");
        serde_json::from_value::<talia_contracts_rpc::GuestShareCreateInput>(call.payload)
            .expect("the request");
    }
}
