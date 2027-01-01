//! What leaves the message field, in the steps the web app takes: the access mode first, then the
//! pictures, then the message.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::attached::words;
use crate::client::Call;
use crate::commands::{self, Delivery};
use crate::places::files::{self, File};
use crate::turns::{compact, plan};

/// The largest picture the server takes, and how many go with one message.
pub const LARGEST_PICTURE: usize = 10 * 1024 * 1024;
pub const MOST_PICTURES: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// Of this app, by which the words name it. Empty: they cannot.
    pub id: String,
    pub name: String,
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub mime: &'static str,
    pub bytes: Arc<[u8]>,
    /// What a SnapShot says about its picture (`SnapShotSource`).
    pub source: Option<Arc<Value>>,
}

impl Picture {
    /// None for what is not a picture the server takes: it is read from the first bytes.
    #[must_use]
    pub fn new(name: &str, bytes: Vec<u8>) -> Option<Self> {
        let mime = match bytes.as_slice() {
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
            [b'G', b'I', b'F', b'8', ..] => "image/gif",
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => "image/webp",
            _ => return None,
        };
        (bytes.len() <= LARGEST_PICTURE).then(|| Self {
            id: String::new(),
            name: name.to_owned(),
            mime,
            bytes: bytes.into(),
            source: None,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outgoing {
    /// The message's id where the sender shows it before the server answers; empty: it is given
    /// one here.
    pub id: String,
    pub text: String,
    /// Waits for the running turn to end instead of going into it.
    pub queue: bool,
    /// A turn was about to begin in its thread when it was sent, which the list may not say yet: it
    /// goes into that one, if it does not wait for its end.
    pub follows: bool,
    pub pictures: Vec<Picture>,
    /// Other files, which the server has by now.
    pub files: Vec<File>,
    /// The model selection, if another than the thread's was chosen.
    pub model: Option<Value>,
    /// The runtime mode, if another than the thread's was chosen.
    pub access: Option<&'static str>,
    /// The thread is in plan mode, which the web app leaves with its next message.
    pub leave_plan: bool,
    /// The records that the words point at with their links.
    pub context: Option<Value>,
    /// A `/compact` goes first, and the message waits behind it: the user came back to a thread
    /// whose prompt cache has run out.
    pub compact_first: bool,
    /// The agent is not given the earlier messages (`/clear`).
    pub fresh: bool,
    /// The background work that waited for what the message says is done. A talia server then takes
    /// it for the agent's again; any other one leaves the field out.
    pub done: Vec<String>,
}

/// A message on its way.
pub(crate) struct Sending {
    pub thread: String,
    pub message: Outgoing,
    /// The command's and the message's id.
    pub id: String,
    pub running: bool,
    /// The pictures as the server stored them.
    stored: Option<Value>,
    access_set: bool,
    plan_left: bool,
    compacted: bool,
    /// The turn that it was to go into took it no more.
    too_late: bool,
    /// A Stop of its thread was pressed here since it was sent: it is to start nothing any more.
    pub stopped: bool,
    step: Step,
}

/// Why a message comes back that was sent before the Stop.
pub(crate) const STOPPED: &str = "The turn was stopped first.";

/// How the server ends the refusal of a message for a turn that is being stopped, or is over.
const TOO_LATE: &str = "cannot be steered.";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Access,
    Mode,
    Pictures,
    Compact,
    Message,
}

impl Sending {
    pub fn new(thread: String, message: Outgoing, id: String, running: bool) -> Self {
        Self {
            thread,
            message,
            id,
            running,
            stored: None,
            access_set: false,
            plan_left: false,
            compacted: false,
            too_late: false,
            stopped: false,
            step: Step::Message,
        }
    }

    /// The next request: its method and payload. `id` is for a step that is its own command.
    pub fn next(&mut self, id: &str) -> (&'static str, Value) {
        let dispatch = "orchestration.dispatchCommand";
        if let Some(mode) = self.message.access
            && !self.access_set
        {
            self.step = Step::Access;
            return (dispatch, commands::access(id, &self.thread, mode));
        }
        if self.message.leave_plan && !self.plan_left {
            self.step = Step::Mode;
            return (dispatch, plan::leave_plan_mode(id, &self.thread));
        }
        if !self.message.pictures.is_empty() && self.stored.is_none() {
            self.step = Step::Pictures;
            let pictures: Vec<Value> = self.message.pictures.iter().map(upload).collect();
            let payload = json!({
                "threadId": self.thread,
                "messageId": self.id,
                "attachments": pictures,
            });
            return ("assets.persistChatAttachments", payload);
        }
        if self.message.compact_first && !self.compacted {
            self.step = Step::Compact;
            let mut payload = commands::message(id, &self.thread, compact::COMMAND, Delivery::Auto);
            payload["idleCompaction"] = "onReturn".into();
            if let Some(model) = &self.message.model {
                payload["modelSelection"] = model.clone();
            }
            return (dispatch, payload);
        }
        self.step = Step::Message;
        // A message that is to wait says so whatever the list says, as in the web app: the turn
        // may be one the list has not heard of yet, and the server would steer it into that.
        let waits = self.message.queue || self.message.compact_first || self.too_late;
        // For the same reason a message that goes into a turn says that: left to itself, the server
        // would queue it behind a turn that is not ready for it yet.
        let ahead = self.running || self.message.follows;
        let delivery = match (waits, ahead) {
            (true, _) => Delivery::Queue,
            (false, true) => Delivery::Steer,
            (false, false) => Delivery::Auto,
        };
        let mut payload = {
            let message = &self.message;
            let text = words::text(&message.text, &message.pictures, &message.files);
            commands::message(&self.id, &self.thread, text, delivery)
        };
        if self.too_late {
            // The server has refused the command of the message's own id. The message keeps it.
            payload["commandId"] = id.into();
        }
        if let Some(stored) = &self.stored {
            payload["attachments"] = stored.clone();
        }
        if !self.message.files.is_empty() {
            let pictures = payload["attachments"].take();
            payload["attachments"] = files::with(pictures, &self.message.files);
        }
        if let Some(model) = &self.message.model {
            payload["modelSelection"] = model.clone();
        }
        let message = &self.message;
        let stored = self.stored.as_ref().unwrap_or(&Value::Null);
        let context = message.context.clone();
        // A null is what no server takes.
        if let Some(context) = words::bound(context, &message.pictures, stored, &message.files) {
            payload["context"] = context;
        }
        if message.fresh {
            payload["freshContext"] = true.into();
        }
        if !message.done.is_empty() {
            payload["doneTaskIds"] = message.done.clone().into();
        }
        (dispatch, payload)
    }

    /// The last request was the message itself, not a step before it.
    pub fn at_message(&self) -> bool {
        self.step == Step::Message
    }

    /// Takes a refusal of the last request. True when the message goes once more: its turn was being
    /// stopped as it came, which can be known there alone, and now it waits for the end of that.
    /// Not after a Stop that was pressed here later: who presses it wants the work to end.
    pub fn goes_after(&mut self, refusal: &mut String) -> bool {
        if !self.at_message() || self.too_late || !refusal.ends_with(TOO_LATE) {
            return false;
        }
        if self.stopped {
            STOPPED.clone_into(refusal);
            return false;
        }
        self.too_late = true;
        true
    }

    /// Takes the answer to the last request. False when the message itself was taken.
    pub fn goes_on(&mut self, answer: Option<Value>) -> bool {
        match self.step {
            Step::Access => self.access_set = true,
            Step::Mode => self.plan_left = true,
            Step::Pictures => {
                let stored =
                    answer.and_then(|mut answer| answer.get_mut("attachments").map(Value::take));
                let stored = stored.unwrap_or_else(|| json!([]));
                self.stored = Some(with_sources(stored, &self.message.pictures));
            }
            Step::Compact => self.compacted = true,
            Step::Message => return false,
        }
        true
    }
}

/// Has the server keep the pictures of a message before the message names them.
#[must_use]
pub fn persist(thread: &str, message: &str, pictures: &[Picture]) -> Call {
    let pictures: Vec<Value> = pictures.iter().map(upload).collect();
    let payload = json!({"threadId": thread, "messageId": message, "attachments": pictures});
    Call::change("assets.persistChatAttachments", payload)
}

/// What the server answered for the stored pictures, with what each SnapShot says about its own:
/// the server keeps the file only, and the web app's upload store adds this to every way of
/// sending.
#[must_use]
pub fn with_sources(mut stored: Value, pictures: &[Picture]) -> Value {
    for (at, picture) in pictures.iter().enumerate() {
        if let (Some(source), Some(kept)) = (&picture.source, stored.get_mut(at)) {
            kept["source"] = source.as_ref().clone();
        }
    }
    stored
}

pub(crate) fn upload(picture: &Picture) -> Value {
    let data = STANDARD.encode(&picture.bytes);
    let mut upload = json!({
        "type": "image",
        "name": picture.name,
        "mimeType": picture.mime,
        "sizeBytes": picture.bytes.len(),
        "dataUrl": format!("data:{};base64,{data}", picture.mime),
    });
    if let Some(source) = &picture.source {
        upload["source"] = source.as_ref().clone();
    }
    upload
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_session_is_asked_for_with_the_message() {
        let message = Outgoing {
            id: String::new(),
            text: "Go".into(),
            queue: false,
            follows: false,
            pictures: Vec::new(),
            files: Vec::new(),
            model: None,
            access: None,
            leave_plan: false,
            context: None,
            compact_first: false,
            fresh: true,
            done: Vec::new(),
        };
        let mut sending = Sending::new("t1".into(), message.clone(), "m1".into(), false);
        assert_eq!(sending.next("c1").1["freshContext"], true);
        let kept = Outgoing {
            fresh: false,
            ..message
        };
        let mut sending = Sending::new("t1".into(), kept, "m2".into(), false);
        assert!(sending.next("c2").1.get("freshContext").is_none());
    }

    #[test]
    fn a_message_with_pictures_and_another_access_takes_three_steps() {
        let picture = Picture::new("shot.png", b"\x89PNG\r\n".to_vec()).expect("a picture");
        let message = Outgoing {
            id: String::new(),
            text: "look".into(),
            queue: true,
            follows: false,
            pictures: vec![picture],
            files: Vec::new(),
            model: Some(json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5"})),
            access: Some("full-access"),
            leave_plan: true,
            context: Some(json!({"version": 1, "records": []})),
            compact_first: false,
            fresh: false,
            done: Vec::new(),
        };
        let mut sending = Sending::new("t".into(), message, "command:1".into(), true);

        let (_, access) = sending.next("command:2");
        assert_eq!(access["type"], "thread.runtime-mode.set");
        assert!(sending.goes_on(None));

        let (_, mode) = sending.next("command:9");
        assert_eq!(mode["type"], "thread.interaction-mode.set");
        assert_eq!(mode["interactionMode"], "default");
        assert!(sending.goes_on(None));

        let (method, upload) = sending.next("command:3");
        assert_eq!(method, "assets.persistChatAttachments");
        assert_eq!(upload["attachments"][0]["mimeType"], "image/png");
        assert_eq!(
            upload["attachments"][0]["dataUrl"],
            "data:image/png;base64,iVBORw0K"
        );
        assert!(sending.goes_on(Some(json!({"attachments": [{"id": "a"}]}))));

        let (_, dispatch) = sending.next("command:4");
        assert_eq!(dispatch["commandId"], "command:1");
        assert_eq!(dispatch["dispatchMode"]["type"], "queue_after_active");
        assert_eq!(dispatch.get("deliveryIntent"), None);
        assert_eq!(dispatch["attachments"], json!([{"id": "a"}]));
        assert_eq!(dispatch["modelSelection"]["model"], "claude-opus-5-5");
        assert_eq!(dispatch["context"]["version"], 1);
        assert!(!sending.goes_on(None));
    }

    #[test]
    fn a_compaction_goes_once_before_the_message_which_waits_behind_it() {
        let message = Outgoing {
            text: "go on".into(),
            compact_first: true,
            ..Outgoing::default()
        };
        let mut sending = Sending::new("t".into(), message, "command:1".into(), false);

        let (_, compaction) = sending.next("command:2");
        assert_eq!(compaction["text"], "/compact");
        assert_eq!(compaction["idleCompaction"], "onReturn");
        assert_eq!(compaction["messageId"], "command:2");
        assert!(!sending.at_message());
        assert!(sending.goes_on(None));

        let (_, dispatch) = sending.next("command:3");
        assert_eq!(dispatch["commandId"], "command:1");
        assert_eq!(dispatch["text"], "go on");
        assert_eq!(dispatch["dispatchMode"]["type"], "queue_after_active");
        assert_eq!(dispatch.get("idleCompaction"), None);
        assert!(!sending.goes_on(None));
    }

    #[test]
    fn a_picture_alone_goes_with_its_record_and_words_for_the_agent() {
        let picture = Picture::new("shot.png", b"\x89PNG\r\n".to_vec()).expect("a picture");
        let picture = Picture {
            id: "p1".into(),
            ..picture
        };
        let message = Outgoing {
            pictures: vec![picture],
            ..Outgoing::default()
        };
        let mut sending = Sending::new("t".into(), message, "command:1".into(), false);

        sending.next("command:2");
        assert!(sending.goes_on(Some(json!({"attachments": [{"id": "a"}]}))));
        let (_, dispatch) = sending.next("command:3");

        assert_eq!(dispatch["attachments"], json!([{"id": "a"}]));
        assert_eq!(dispatch["text"], crate::side::ATTACHMENTS_ONLY);
        let record = &dispatch["context"]["records"][0];
        assert_eq!(record["contextId"], "image_p1");
        assert_eq!(record["attachmentId"], "a");
    }

    #[test]
    fn a_queued_message_waits_even_before_the_list_says_a_turn_runs() {
        let message = Outgoing {
            text: "later".into(),
            queue: true,
            ..Outgoing::default()
        };
        let mut sending = Sending::new("t".into(), message, "command:1".into(), false);

        let (_, dispatch) = sending.next("command:2");

        assert_eq!(dispatch["dispatchMode"]["type"], "queue_after_active");
        assert_eq!(dispatch.get("deliveryIntent"), None);
    }

    #[test]
    fn a_message_goes_into_a_turn_that_was_ahead_or_runs_unless_it_waits() {
        for (queue, follows, running, intent) in [
            (false, false, false, Some("auto")),
            (false, true, false, Some("steer")),
            (false, false, true, Some("steer")),
            (false, true, true, Some("steer")),
            (true, false, false, None),
            (true, true, false, None),
            (true, false, true, None),
            (true, true, true, None),
        ] {
            let case = format!("queue {queue}, follows {follows}, running {running}");
            let message = Outgoing {
                text: "and this".into(),
                queue,
                follows,
                ..Outgoing::default()
            };
            let mut sending = Sending::new("t".into(), message, "command:1".into(), running);
            let (_, dispatch) = sending.next("command:2");
            assert_eq!(dispatch["deliveryIntent"].as_str(), intent, "{case}");
            let waits = dispatch["dispatchMode"]["type"] == "queue_after_active";
            assert_eq!(waits, queue, "{case}");
        }
    }

    /// A Stop from another window.
    #[test]
    fn a_message_whose_turn_is_stopped_as_it_comes_waits_for_the_end_of_that() {
        let refusal = &mut "Target run r is stopping and cannot be steered.".to_owned();
        let message = Outgoing {
            text: "and this".into(),
            access: Some("full-access"),
            ..Outgoing::default()
        };
        let mut sending = Sending::new("t".into(), message, "command:1".into(), true);
        sending.next("command:2");
        assert!(!sending.goes_after(refusal), "its access was refused");
        sending.goes_on(None);
        let (_, first) = sending.next("command:3");
        assert_eq!(first["deliveryIntent"], "steer");
        assert!(!sending.goes_after(&mut "Thread t is not active.".to_owned()));

        assert!(sending.goes_after(refusal));
        let (_, again) = sending.next("command:4");
        assert_eq!(again["dispatchMode"]["type"], "queue_after_active");
        assert_eq!(again.get("deliveryIntent"), None);
        assert_eq!(again["messageId"], "command:1");
        assert_eq!(again["commandId"], "command:4");
        assert!(!sending.goes_after(refusal), "once");
    }

    #[test]
    fn only_pictures_the_server_takes_are_attached() {
        assert!(Picture::new("notes.txt", b"hello".to_vec()).is_none());
        let jpeg = Picture::new("a.jpg", vec![0xFF, 0xD8, 0xFF, 0]).expect("a picture");
        assert_eq!(jpeg.mime, "image/jpeg");
    }
}
