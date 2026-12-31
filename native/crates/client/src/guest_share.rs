//! Showing one thread to a guest: who may make the link, what the server says of the share, and
//! what is sent (`GuestShareControls.tsx`, `guestShareAvailability.ts`,
//! `packages/contracts/src/guestShare.ts`).
//!
//! Whoever has the link sees the thread. It is a [`Secret`] from the server's answer on, and the
//! server says it only once: the share that a thread carries does not have it.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::access::{Secret, WRITE};
use crate::approval_text;
use crate::client::Call;
use crate::details_card;
use crate::time::{self, Millis};

/// Said where a link would be made while the machine is reached over the port that is open at home for
/// the devices of the account.
pub const UNENCRYPTED: &str = "This device reaches the machine over the local network, where nothing \
    encrypts the link. Make it on the machine itself, or move Talia Connect to the top of the \
    machine's routes and try again.";
/// The switch in Settings > Labs.
pub const SETTING: &str = "guestSharingEnabled";
/// What making a link takes beside [`WRITE`]: to see the thread.
const READ: &str = "orchestration:read";

/// How many empty lines, and how many spaces, stand as they were written. More of them become words
/// that say so: they would push what is written before or after them out of sight.
const EMPTY_LINES: usize = 3;
const SPACES: usize = 24;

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

/// The switch is off: the server lets no guest in, and does so again once it is on.
#[must_use]
pub fn paused(config: &Value) -> bool {
    config["settings"][SETTING] == json!(false)
}

/// The share of a thread, as its record carries it. The agent gets the guest's name, their words, and
/// the name and the type of each file as they are, so the owner has to see all of them: each character
/// that a screen would not draw stands here by its name, and nothing is cut.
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
                    text: gathered(&approval_text::named(
                        message["text"].as_str().unwrap_or_default(),
                    )),
                    attachments: { message["attachments"].as_array() }
                        .map(|files| files.iter().map(file).collect())
                        .unwrap_or_default(),
                })
            });
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            expires: value["expiresAt"].as_str().and_then(time::millis),
            guest: { value["guestName"].as_str() }.map(line),
            waiting: waiting.collect(),
        })
    }

    /// The share stays on the thread after that, until somebody ends it.
    #[must_use]
    pub fn expired(&self, now: Millis) -> bool {
        self.expires.is_some_and(|at| at <= now)
    }

    /// What the mark over the thread says; `paused`: the switch is off.
    #[must_use]
    pub fn said(&self, now: Millis, paused: bool) -> String {
        if self.expired(now) {
            return "Guest link expired".to_owned();
        }
        if paused {
            return "Guest link paused".to_owned();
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

/// A file of a guest's message, its name as it is shown.
fn file(stored: &Value) -> Value {
    let mut file = stored.clone();
    for field in ["name", "mimeType"] {
        if let Some(words) = stored[field].as_str() {
            file[field] = json!(line(words));
        }
    }
    file
}

/// All of a name, on one line.
fn line(name: &str) -> String {
    gathered(&approval_text::line(name, usize::MAX))
}

/// Drawn as nothing: a space of any kind, and the Braille pattern without a dot.
fn is_blank(one: char) -> bool {
    one.is_whitespace() || one == '\u{2800}'
}

/// `text` with a long run of empty lines or of spaces as words that say so.
fn gathered(text: &str) -> String {
    let mut lines = Vec::new();
    let mut empty = Vec::new();
    for line in text.split('\n') {
        if line.chars().all(is_blank) {
            empty.push(line);
        } else {
            end_empty(&mut empty, &mut lines);
            lines.push(spaced(line));
        }
    }
    end_empty(&mut empty, &mut lines);
    lines.join("\n")
}

fn end_empty(empty: &mut Vec<&str>, lines: &mut Vec<String>) {
    if empty.len() > EMPTY_LINES {
        lines.push(format!("({} empty lines)", empty.len()));
        empty.clear();
    }
    lines.extend(empty.drain(..).map(spaced));
}

fn spaced(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(first) = rest.chars().next() {
        let blank = is_blank(first);
        let end = rest.find(|one: char| is_blank(one) != blank);
        let (run, after) = rest.split_at(end.unwrap_or(rest.len()));
        match run.chars().count() {
            count if blank && count > SPACES => out.push_str(&format!(" ({count} spaces) ")),
            _ => out.push_str(run),
        }
        rest = after;
    }
    out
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
            (share.said(end - 1, false).as_str(), share.from()),
            ("Guest link active", "Guest")
        );
        assert_eq!(share.said(end, false), "Guest link expired");
        value["guestName"] = json!("Ada");
        let share = Share::read(&value).expect("a share");
        assert_eq!(
            (share.said(end - 1, false).as_str(), share.from()),
            ("Ada is a guest", "Ada")
        );
        // The switch is off; an expired link does not work again when it is on.
        assert_eq!(share.said(end - 1, true), "Guest link paused");
        assert_eq!(share.said(end, true), "Guest link expired");
        assert_eq!(Share::read(&Value::Null), None);
        assert_eq!(waiting_words(1), "1 guest message waiting");
        assert_eq!(waiting_words(2), "2 guest messages waiting");
    }

    #[test]
    fn only_a_switch_that_is_off_pauses_the_links() {
        assert!(paused(&json!({"settings": {"guestSharingEnabled": false}})));
        assert!(!paused(&json!({"settings": {"guestSharingEnabled": true}})));
        // The settings are not here yet.
        assert!(!paused(&Value::Null));
    }

    #[test]
    fn what_a_guest_wrote_shows_every_character_that_a_screen_would_not_draw() {
        let share = |name: &str, text: &str, file: &str| {
            let value = json!({
                "id": "share-1", "guestName": name,
                "messages": [{"id": "m1", "text": text, "status": "pending",
                    "attachments": [{"type": "file", "id": "f1", "name": file, "sizeBytes": 3}]}],
            });
            Share::read(&value).expect("a share")
        };
        // Tags, a character without width, one that turns the direction, a bell.
        let hidden = share(
            "A\u{200B}da",
            "Thanks!\u{E0068}\u{E0069}\nNow\u{200B} \u{202E}go\u{7}",
            "notes\u{202E}txt.exe",
        );
        assert_eq!(hidden.from(), "AU+200Bda");
        assert_eq!(hidden.said(0, false), "AU+200Bda is a guest");
        assert_eq!(
            hidden.waiting[0].text,
            "Thanks!U+E0068U+E0069\nNowU+200B U+202EgoU+0007"
        );
        let files = crate::attached::attached(&hidden.waiting[0].attachments);
        assert_eq!(files[0].name, "notesU+202Etxt.exe");
        assert_eq!((files[0].id.as_str(), files[0].size), ("f1", 3));
        // A name is one line, and all of it.
        let name = "please ".repeat(36) + "a.csv";
        let long = share(&format!("Ada\nis {}", "x".repeat(90)), "", &name);
        assert_eq!(long.from(), format!("Ada is {}", "x".repeat(90)));
        let files = crate::attached::attached(&long.waiting[0].attachments);
        assert_eq!(files[0].name, name);
        // Everything else stays as it was written.
        let plain = "Ein Schiff, 船, ein Leuchtturm \u{1F469}\u{200D}\u{1F52C}\n\tund Zeilen";
        let shown = share("Zoë", plain, "Zeiten für März.csv");
        assert_eq!(
            (shown.from(), shown.waiting[0].text.as_str()),
            ("Zoë", plain)
        );
        let files = crate::attached::attached(&shown.waiting[0].attachments);
        assert_eq!(files[0].name, "Zeiten für März.csv");
    }

    #[test]
    fn empty_room_does_not_push_words_out_of_sight() {
        let between = |room: &str| gathered(&format!("First.{room}Last."));
        for few in ["\n", "\n\n\n\n", " ", "\n    indented ", "\n\u{2800}\n"] {
            assert_eq!(between(few), format!("First.{few}Last."), "{few:?}");
        }
        assert_eq!(between(&"\n".repeat(5)), "First.\n(4 empty lines)\nLast.");
        let hundred = "First.\n(100 empty lines)\nLast.";
        assert_eq!(between(&"\n".repeat(101)), hundred);
        // Lines that only look empty.
        for blank in [
            " ",
            "\t",
            "\u{A0}",
            "\u{3000}",
            "\u{2800}",
            "\u{2800} \u{2800}",
        ] {
            let lines = format!("\n{blank}").repeat(100) + "\n";
            assert_eq!(between(&lines), hundred, "{blank:?}");
        }
        for blank in [" ", "\u{A0}", "\u{2800}"] {
            let run = blank.repeat(300);
            assert_eq!(between(&run), "First. (300 spaces) Last.", "{blank:?}");
            let line = format!("\n{run}\n");
            assert_eq!(between(&line), "First.\n (300 spaces) \nLast.", "{blank:?}");
        }
        // At the end and at the beginning too.
        let around = "\n".repeat(9) + "Words" + &"\n\u{2800}".repeat(9);
        assert_eq!(gathered(&around), "(9 empty lines)\nWords\n(9 empty lines)");
        assert_eq!(gathered(""), "");
        // So in names and types.
        let value = json!({
            "id": "share-1", "guestName": format!("A{}da", "\u{2800}".repeat(38)),
            "messages": [{"id": "m1", "text": "", "status": "pending", "attachments": [
                {"type": "file", "id": "f1", "name": format!("a{}b.csv", "\u{2800}".repeat(90)),
                    "mimeType": "text/x\u{200B}y", "sizeBytes": 3},
            ]}],
        });
        let share = Share::read(&value).expect("a share");
        assert_eq!(share.from(), "A (38 spaces) da");
        let files = crate::attached::attached(&share.waiting[0].attachments);
        assert_eq!(files[0].name, "a (90 spaces) b.csv");
        assert_eq!(files[0].mime, "text/xU+200By");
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
