//! One socket's conversation, as upstream's `rpc/session.ts` holds it: what goes out for a request,
//! and what an incoming frame means. No I/O and no clock.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::own_words;
use crate::refusals;

/// Named in the server's list of signed-in devices, which reads the system from it.
pub(crate) const AGENT: &str = if cfg!(target_os = "macos") {
    "talia-desktop (Macintosh)"
} else {
    "talia-desktop (Linux)"
};

/// The most chunks one `Ack` may stand for (`DEFAULT_SOCKET_ACK_WINDOW`).
const LARGEST_WINDOW: u32 = 4;
/// Every part of a frame but the last starts with it.
const PART: char = '\u{1e}';

pub type RequestId = u64;

/// `/ws` with what this client can do. The session goes into a header.
///
/// `settingsSecretReferences`: settings name the secret provider a credential is read from,
/// where an older client is told only that there is one. `httpUsageLimitSources`: usage
/// providers other than a hub are shown at all.
#[must_use]
pub fn socket_url(origin: &str) -> String {
    let origin = origin.replacen("http", "ws", 1);
    let protocol = crate::http::PROTOCOL;
    format!(
        "{origin}/ws?orchestrationProtocol={protocol}&frameParts=1&ackWindow={LARGEST_WINDOW}\
         &clientCapabilities=settingsSecretReferences,httpUsageLimitSources"
    )
}

pub enum Message {
    /// Items of a stream.
    Chunk(RequestId, Vec<Box<RawValue>>),
    /// The answer to a call with what it returns, or the end of a stream.
    Exit(RequestId, Result<Option<Box<RawValue>>, Refusal>),
    /// The server gave up on the whole socket.
    Defect(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// `_tag` of the contract's error, or empty for a defect.
    pub tag: String,
    /// What it says. Of the errors that [`refusals::read`] names the JSON of their fields, which
    /// `commits::refusal_words` and the pages of their own put into words.
    pub text: String,
}

/// What came in, and the `Ack` to send for it.
#[derive(Default)]
pub struct Received {
    pub message: Option<Message>,
    pub reply: Option<String>,
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "_tag")]
    tag: String,
    /// The server writes an id back as it came, a number or its text.
    #[serde(default, rename = "requestId")]
    request: Value,
    #[serde(default)]
    values: Vec<Box<RawValue>>,
    #[serde(default)]
    exit: Option<Exit>,
    #[serde(default)]
    defect: Value,
}

#[derive(Deserialize)]
struct Exit {
    #[serde(rename = "_tag")]
    tag: String,
    #[serde(default)]
    cause: Vec<Value>,
    #[serde(default)]
    value: Option<Box<RawValue>>,
}

pub struct Conversation {
    next: RequestId,
    window: u32,
    /// Open streams: chunks since the last `Ack`, and how many one `Ack` stands for.
    streams: HashMap<RequestId, (u32, u32)>,
    parts: String,
    /// The request that the frame under way is about.
    about: Option<RequestId>,
}

impl Conversation {
    /// `window` is what the server says it can do (`wsAckWindow`).
    #[must_use]
    pub fn new(window: Option<u32>) -> Self {
        Self {
            next: 0,
            window: window.unwrap_or(1).clamp(1, LARGEST_WINDOW),
            streams: HashMap::new(),
            parts: String::new(),
            about: None,
        }
    }

    pub fn request(&mut self, method: &str, payload: &Value) -> (RequestId, String) {
        let id = self.next;
        self.next += 1;
        // The server holds a terminal's output back by bytes and takes one `Ack` for one chunk
        // whatever was agreed on (`SOCKET_BYTE_WINDOWED_STREAMS`).
        let window = match method {
            "terminal.attach" | "terminal.observe" => 1,
            _ => self.window,
        };
        self.streams.insert(id, (0, window));
        let text = talia_json::stringify(&json!({
            "_tag": "Request", "id": id.to_string(), "tag": method, "payload": payload,
            "headers": [],
        }));
        (id, text)
    }

    /// Ends a stream. Chunks that were under way are dropped by [`Self::receive`].
    pub fn interrupt(&mut self, id: RequestId) -> Option<String> {
        self.streams.remove(&id)?;
        Some(talia_json::stringify(&json!({
            "_tag": "Interrupt", "requestId": id.to_string(), "interruptors": [],
        })))
    }

    #[must_use]
    pub fn ping() -> String {
        r#"{"_tag":"Ping"}"#.to_owned()
    }

    /// Which request this frame is about, also one that was ended. Asked before [`Self::receive`]:
    /// only the first part of a frame says it.
    pub fn about(&mut self, frame: &str) -> Option<RequestId> {
        if self.parts.is_empty() {
            self.about = named(frame.strip_prefix(PART).unwrap_or(frame));
        }
        self.about
    }

    /// Whether more parts of a frame have to come.
    #[must_use]
    pub fn is_amid(&self) -> bool {
        !self.parts.is_empty()
    }

    /// # Errors
    /// When the frame is not one of the protocol: the socket is of no more use.
    pub fn receive(&mut self, frame: &str) -> Result<Received, String> {
        if let Some(part) = frame.strip_prefix(PART) {
            self.parts.push_str(part);
            return Ok(Received::default());
        }
        if self.parts.is_empty() {
            return self.whole(frame);
        }
        let mut whole = std::mem::take(&mut self.parts);
        whole.push_str(frame);
        self.whole(&whole)
    }

    fn whole(&mut self, text: &str) -> Result<Received, String> {
        let envelope: Envelope = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let id = match &envelope.request {
            Value::String(id) => id.parse().ok(),
            Value::Number(id) => id.as_u64(),
            _ => None,
        };
        let mut received = Received::default();
        match (envelope.tag.as_str(), id) {
            ("Chunk", Some(id)) => {
                let Some((chunks, window)) = self.streams.get_mut(&id) else {
                    return Ok(received);
                };
                *chunks += 1;
                if *chunks >= *window {
                    *chunks = 0;
                    received.reply = Some(talia_json::stringify(
                        &json!({"_tag": "Ack", "requestId": id.to_string()}),
                    ));
                }
                received.message = Some(Message::Chunk(id, envelope.values));
            }
            ("Exit", Some(id)) => {
                if self.streams.remove(&id).is_some() {
                    let exit = envelope.exit.ok_or("an Exit without an exit")?;
                    received.message = Some(Message::Exit(id, answer(exit)));
                }
            }
            ("Defect", _) => {
                received.message = Some(Message::Defect(said(&envelope.defect)));
            }
            _ => {}
        }
        Ok(received)
    }
}

/// The request at the head of a frame, which may lack its end.
fn named(frame: &str) -> Option<RequestId> {
    const NAME: &[u8] = b"\"requestId\":";
    /// Its place is before the values, after the tag.
    const HEAD: usize = 128;
    let head = &frame.as_bytes()[..frame.len().min(HEAD)];
    let at = head.windows(NAME.len()).position(|here| here == NAME)?;
    let rest = &head[at + NAME.len()..];
    let digits: String = { rest.strip_prefix(b"\"").unwrap_or(rest).iter() }
        .map_while(|byte| byte.is_ascii_digit().then_some(char::from(*byte)))
        .collect();
    digits.parse().ok()
}

/// What an error says: its own `message`, or the words for its fields. Only of the few whose
/// fields are read elsewhere ([`refusals::read`]) it is their JSON.
pub(crate) fn said(value: &Value) -> String {
    let value = &own_words::renamed(value);
    if let Some(text) = value.as_str().or_else(|| value["message"].as_str()) {
        return own_words::said(text).into_owned();
    }
    let tag = value["_tag"].as_str().unwrap_or_default();
    if refusals::read(value) {
        talia_json::stringify(value)
    } else {
        refusals::words(tag, value)
    }
}

/// A thread cannot be read because the server has none of its id. Only the innermost cause of the
/// error says so.
fn of_no_thread(error: &Value) -> bool {
    let causes = std::iter::successors(Some(error), |error| error.get("cause"));
    error["_tag"] == "OrchestrationV2GetThreadProjectionError"
        && causes
            .skip(1)
            .any(|cause| cause["name"] == "ProjectionStoreThreadNotFoundError")
}

/// What a refusal says whose request the server only interrupted: it is stopping.
pub const INTERRUPTED: &str = "The server interrupted the request.";

fn answer(exit: Exit) -> Result<Option<Box<RawValue>>, Refusal> {
    if exit.tag == "Success" {
        return Ok(exit.value);
    }
    let error = exit.cause.iter().find_map(|cause| cause.get("error"));
    let defect = exit.cause.iter().find_map(|cause| cause.get("defect"));
    Err(match (error, defect) {
        (Some(error), _) => {
            let mut tag = error["_tag"].as_str().unwrap_or_default().to_owned();
            if tag == "ProjectReadFileError" && error["failure"] == "binary_file" {
                crate::file_link::BINARY.clone_into(&mut tag);
            }
            // Why a linked thread could not be read is in its other fields.
            let text = match tag == crate::linked::NOT_READ {
                true => talia_json::stringify(&own_words::renamed(error)),
                false if of_no_thread(error) => crate::thread::GONE.to_owned(),
                false => said(error),
            };
            Refusal { tag, text }
        }
        (None, Some(defect)) => Refusal {
            tag: String::new(),
            text: said(defect),
        },
        (None, None) => Refusal {
            tag: String::new(),
            text: INTERRUPTED.to_owned(),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(conversation: &mut Conversation, frame: &str) -> Option<String> {
        conversation.receive(frame).unwrap().reply
    }

    #[test]
    fn a_frame_says_what_it_is_about_also_in_parts_and_after_the_end() {
        let mut conversation = Conversation::new(Some(4));
        let (id, _) = conversation.request("orchestration.subscribeThread", &json!({}));
        let chunk = format!(r#"{{"_tag":"Chunk","requestId":"{id}","values":["{{}}"]}}"#);
        let (start, rest) = chunk.split_at(chunk.len() - 5);
        for _ in 0..2 {
            for (frame, is_amid) in [(format!("{PART}{start}"), true), (rest.to_owned(), false)] {
                assert_eq!(conversation.about(&frame), Some(id));
                conversation.receive(&frame).unwrap();
                assert_eq!(conversation.is_amid(), is_amid);
            }
            // What the server had sent by then still comes.
            conversation.interrupt(id);
        }
        assert_eq!(conversation.about(r#"{"_tag":"Pong"}"#), None);
        assert_eq!(
            conversation.about(r#"{"_tag":"Exit","requestId":7}"#),
            Some(7)
        );
    }

    #[test]
    fn every_chunk_of_a_terminal_gets_its_ack() {
        let mut conversation = Conversation::new(Some(4));
        let (id, _) = conversation.request("terminal.attach", &json!({}));
        let chunk = format!(r#"{{"_tag":"Chunk","requestId":"{id}","values":[1]}}"#);
        for _ in 0..3 {
            let received = conversation.receive(&chunk).expect("a frame");
            assert!(received.reply.is_some());
        }
    }

    #[test]
    fn a_window_of_chunks_gets_one_ack_and_a_closed_stream_none() {
        let mut conversation = Conversation::new(Some(9));
        let (id, text) = conversation.request("orchestration.subscribeShell", &json!({}));
        assert_eq!(
            text,
            r#"{"_tag":"Request","id":"0","tag":"orchestration.subscribeShell","payload":{},"headers":[]}"#
        );
        let chunk = r#"{"_tag":"Chunk","requestId":"0","values":[{"kind":"x"}]}"#;
        for _ in 0..3 {
            assert_eq!(reply(&mut conversation, chunk), None);
        }
        let ack = r#"{"_tag":"Ack","requestId":"0"}"#;
        assert_eq!(reply(&mut conversation, chunk).as_deref(), Some(ack));

        assert!(conversation.interrupt(id).is_some());
        assert!(conversation.receive(chunk).unwrap().message.is_none());
    }

    #[test]
    fn a_frame_in_parts_is_joined() {
        let mut conversation = Conversation::new(None);
        conversation.request("orchestration.dispatchCommand", &json!({}));
        let first = "\u{1e}{\"_tag\":\"Exit\",\"requestId\":0,\"exit\":";
        assert!(conversation.receive(first).unwrap().message.is_none());
        let rest =
            r#"{"_tag":"Failure","cause":[{"_tag":"Fail","error":{"_tag":"E","message":"no"}}]}}"#;
        let received = conversation.receive(rest).unwrap();
        let Some(Message::Exit(0, Err(refusal))) = received.message else {
            panic!("not an exit");
        };
        assert_eq!((refusal.tag.as_str(), refusal.text.as_str()), ("E", "no"));
    }

    #[test]
    fn a_thread_the_server_does_not_have_is_told_from_one_it_cannot_read() {
        let refused = |innermost: &str| {
            let mut conversation = Conversation::new(Some(4));
            let (id, _) = conversation.request("orchestration.subscribeThread", &json!({}));
            let error = json!({"_tag": "OrchestrationV2GetThreadProjectionError",
                "message": "Failed to load orchestration V2 thread projection t9.",
                "cause": {"name": "Error", "cause": {"name": innermost}}});
            let frame = json!({"_tag": "Exit", "requestId": id,
                "exit": {"_tag": "Failure", "cause": [{"_tag": "Fail", "error": error}]}});
            let received = conversation.receive(&frame.to_string()).unwrap();
            match received.message {
                Some(Message::Exit(_, Err(refusal))) => refusal.text,
                _ => panic!("no refusal"),
            }
        };
        let gone = refused("ProjectionStoreThreadNotFoundError");
        assert_eq!(gone, crate::thread::GONE);
        assert_ne!(refused("ProjectionStoreReadError"), gone);
    }
}
