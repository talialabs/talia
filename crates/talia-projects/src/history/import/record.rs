//! One line of a session file, as much of it as upstream reads
//! (`TranscriptRecord`). A declared field of the wrong type, `null` included,
//! makes the whole line unreadable, as its schema does.

use serde_json::{Map, Value};

pub(super) enum Content {
    Text(String),
    Blocks(Vec<Block>),
}

pub(super) struct Block {
    pub kind: Option<String>,
    pub text: Option<String>,
}

#[derive(Default)]
pub(super) struct Message {
    pub role: Option<String>,
    pub content: Option<Content>,
    pub model: Option<String>,
}

#[derive(Default)]
pub(super) struct Attachment {
    pub kind: Option<String>,
    pub prompt: Option<Content>,
    pub command_mode: Option<String>,
    pub is_meta: Option<bool>,
}

#[derive(Default)]
pub(super) struct Payload {
    pub id: Option<String>,
    pub session_id: Option<String>,
    pub kind: Option<String>,
    pub role: Option<String>,
    pub message: Option<String>,
    pub model: Option<String>,
    pub cwd: Option<String>,
    pub history_base: Option<Value>,
    pub content: Option<Content>,
    pub turn: Option<Value>,
}

#[derive(Default)]
pub(super) struct Record {
    pub kind: Option<String>,
    pub id: Option<String>,
    pub parent_id: Option<String>,
    pub name: Option<String>,
    pub timestamp: Option<String>,
    pub cwd: Option<String>,
    pub session_id: Option<String>,
    pub ai_title: Option<String>,
    pub custom_title: Option<String>,
    pub is_sidechain: Option<bool>,
    pub is_meta: Option<bool>,
    pub is_compact_summary: Option<bool>,
    pub message: Option<Message>,
    pub attachment: Option<Attachment>,
    pub payload: Option<Payload>,
}

/// `Err` when the field is there and is not what the schema says.
type Field<T> = Result<Option<T>, ()>;

fn field<T>(
    object: &mut Map<String, Value>,
    name: &str,
    read: impl FnOnce(Value) -> Option<T>,
) -> Field<T> {
    match object.remove(name) {
        None => Ok(None),
        Some(value) => read(value).map(Some).ok_or(()),
    }
}

fn text(value: Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text),
        _ => None,
    }
}

fn flag(value: Value) -> Option<bool> {
    value.as_bool()
}

fn object(value: Value) -> Option<Map<String, Value>> {
    match value {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

fn blocks(value: Value) -> Option<Vec<Block>> {
    let Value::Array(items) = value else {
        return None;
    };
    items
        .into_iter()
        .map(|item| {
            let mut item = object(item)?;
            Some(Block {
                kind: field(&mut item, "type", text).ok()?,
                text: field(&mut item, "text", text).ok()?,
            })
        })
        .collect()
}

fn content(value: Value) -> Option<Content> {
    match value {
        Value::String(text) => Some(Content::Text(text)),
        value => blocks(value).map(Content::Blocks),
    }
}

fn message(value: Value) -> Option<Message> {
    let mut value = object(value)?;
    Some(Message {
        role: field(&mut value, "role", text).ok()?,
        content: field(&mut value, "content", content).ok()?,
        model: field(&mut value, "model", text).ok()?,
    })
}

fn attachment(value: Value) -> Option<Attachment> {
    let mut value = object(value)?;
    Some(Attachment {
        kind: field(&mut value, "type", text).ok()?,
        prompt: field(&mut value, "prompt", content).ok()?,
        command_mode: field(&mut value, "commandMode", text).ok()?,
        is_meta: field(&mut value, "isMeta", flag).ok()?,
    })
}

fn payload(value: Value) -> Option<Payload> {
    let mut value = object(value)?;
    let at = &mut value;
    Some(Payload {
        id: field(at, "id", text).ok()?,
        session_id: field(at, "session_id", text).ok()?,
        kind: field(at, "type", text).ok()?,
        role: field(at, "role", text).ok()?,
        message: field(at, "message", text).ok()?,
        model: field(at, "model", text).ok()?,
        cwd: field(at, "cwd", text).ok()?,
        history_base: at.remove("history_base"),
        content: field(at, "content", |value| blocks(value).map(Content::Blocks)).ok()?,
        turn: at.remove("internal_chat_message_metadata_passthrough"),
    })
}

impl Record {
    /// What the line says, `None` when the schema does not take it.
    pub(super) fn decode(value: Value) -> Option<Self> {
        let mut value = object(value)?;
        let at = &mut value;
        Some(Self {
            kind: field(at, "type", text).ok()?,
            id: field(at, "id", text).ok()?,
            parent_id: field(at, "parentId", |value| match value {
                Value::Null => Some(None),
                value => text(value).map(Some),
            })
            .ok()?
            .flatten(),
            name: field(at, "name", text).ok()?,
            timestamp: field(at, "timestamp", text).ok()?,
            cwd: field(at, "cwd", text).ok()?,
            session_id: field(at, "sessionId", text).ok()?,
            ai_title: field(at, "aiTitle", text).ok()?,
            custom_title: field(at, "customTitle", text).ok()?,
            is_sidechain: field(at, "isSidechain", flag).ok()?,
            is_meta: field(at, "isMeta", flag).ok()?,
            is_compact_summary: field(at, "isCompactSummary", flag).ok()?,
            message: field(at, "message", message).ok()?,
            attachment: field(at, "attachment", attachment).ok()?,
            payload: field(at, "payload", payload).ok()?,
        })
    }

    /// Only the tree links of a line the schema does not take
    /// (`decodePiEntryLinks`).
    pub(super) fn links(value: Value) -> Option<Self> {
        let mut value = object(value)?;
        let at = &mut value;
        Some(Self {
            kind: field(at, "type", text).ok()?,
            id: field(at, "id", text).ok()?,
            parent_id: field(at, "parentId", |value| match value {
                Value::Null => Some(None),
                value => text(value).map(Some),
            })
            .ok()?
            .flatten(),
            ..Self::default()
        })
    }

    /// About what the streaming reader of upstream charges for keeping it.
    pub(super) fn weight(&self) -> u64 {
        fn of(text: Option<&String>) -> u64 {
            text.map_or(0, |text| 64 + 2 * text.len() as u64)
        }
        fn content(content: Option<&Content>) -> u64 {
            match content {
                None => 0,
                Some(Content::Text(text)) => 64 + 2 * text.len() as u64,
                Some(Content::Blocks(blocks)) => blocks
                    .iter()
                    .map(|block| 64 + of(block.kind.as_ref()) + of(block.text.as_ref()))
                    .sum(),
            }
        }
        let message = self.message.as_ref();
        let attachment = self.attachment.as_ref();
        let payload = self.payload.as_ref();
        512 + of(self.cwd.as_ref())
            + content(message.and_then(|message| message.content.as_ref()))
            + content(attachment.and_then(|attachment| attachment.prompt.as_ref()))
            + content(payload.and_then(|payload| payload.content.as_ref()))
            + of(payload.and_then(|payload| payload.message.as_ref()))
    }
}
