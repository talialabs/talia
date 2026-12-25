//! A session file's lines as a conversation (`parseAgentSessionRecords`):
//! what the user and the agent said, a name for it and the agent's own id of
//! the session, by which it is taken up again.

use std::collections::{HashMap, HashSet};

#[cfg(test)]
use serde_json::Value;
use talia_contracts_rpc::AgentSessionSource as Source;
use talia_prims::{DateTimeUtc, Zone, js};

use super::record::Record;
use super::text;

/// Claude Code's model name for its own errors, such as "Invalid API key".
const SYNTHETIC: &str = "<synthetic>";
/// The title of the sessions upstream opens to compact one in the background.
pub(super) const COMPACTION: &str = "T3 Code (background compaction)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Assistant,
}

#[derive(Clone)]
pub(crate) struct Message {
    pub role: Role,
    pub text: String,
    pub created_at: String,
}

pub(crate) struct Thread {
    pub source: Source,
    pub session_id: String,
    pub title: String,
    pub model: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub messages: Vec<Message>,
    pub omitted: usize,
}

pub(crate) enum Parsed {
    Thread(Box<Thread>),
    /// Nothing was said in it.
    Empty,
    /// Something was, and it cannot be taken up.
    Unusable,
}

/// What Claude repeats on lines that need not be kept.
#[derive(Default)]
pub(super) struct ClaudeFields {
    session_id: Option<String>,
    pub title: Option<String>,
    pub custom_title: Option<String>,
    model: Option<String>,
}

fn not_blank(text: Option<&String>) -> Option<String> {
    text.map(|text| js::trim(text))
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

pub(super) fn hidden(record: &Record) -> bool {
    record.is_sidechain == Some(true)
        || record.is_meta == Some(true)
        || record.is_compact_summary == Some(true)
        || record.attachment.as_ref().and_then(|at| at.is_meta) == Some(true)
}

impl ClaudeFields {
    pub(super) fn fold(&mut self, record: &Record) {
        if hidden(record) {
            return;
        }
        if let Some(id) = not_blank(record.session_id.as_ref()) {
            self.session_id = Some(id);
        }
        if let Some(title) = text::claude_title(record.ai_title.as_deref()) {
            self.title = Some(title);
        }
        // Claude writes its own title after the user's; an empty one of the
        // user's takes theirs away.
        if let Some(custom) = &record.custom_title {
            self.custom_title = text::claude_title(Some(custom));
        }
        let model = record.message.as_ref().and_then(|said| said.model.as_ref());
        if let Some(model) = not_blank(model).filter(|model| model != SYNTHETIC) {
            self.model = Some(model);
        }
    }
}

/// Who spoke on a Claude line. A prompt sent during a turn is saved as a
/// queued command.
pub(super) fn claude_role(record: &Record) -> Option<Role> {
    match record.kind.as_deref() {
        Some("user") => Some(Role::User),
        Some("assistant") => Some(Role::Assistant),
        Some("attachment") => record
            .attachment
            .as_ref()
            .filter(|at| {
                at.kind.as_deref() == Some("queued_command")
                    && at.command_mode.as_deref() == Some("prompt")
            })
            .map(|_| Role::User),
        _ => None,
    }
}

pub(super) fn claude_visible(record: &Record) -> text::Typed {
    let content = if record.kind.as_deref() == Some("attachment") {
        record.attachment.as_ref().and_then(|at| at.prompt.as_ref())
    } else {
        record
            .message
            .as_ref()
            .and_then(|said| said.content.as_ref())
    };
    let said = text::of(content);
    if claude_role(record) == Some(Role::User) {
        text::claude_typed(&said)
    } else {
        text::Typed {
            title: said.clone(),
            text: said,
        }
    }
}

fn timestamp(value: Option<&String>, fallback: &str) -> String {
    value
        .and_then(|value| DateTimeUtc::parse_in(value, &Zone::utc()))
        .map_or_else(|| fallback.to_owned(), DateTimeUtc::format_iso)
}

pub(super) fn is_pi_conversation(record: &Record) -> Option<Role> {
    if record.kind.as_deref() != Some("message") {
        return None;
    }
    match record.message.as_ref()?.role.as_deref()? {
        "user" => Some(Role::User),
        "assistant" => Some(Role::Assistant),
        _ => None,
    }
}

/// Pi keeps the branches the user left in the file; the one in use runs from
/// the last line back to the first.
fn pi_branch(records: &[Record]) -> Vec<&Record> {
    let entries: Vec<&Record> = records
        .iter()
        .filter(|record| record.kind.as_deref() != Some("session"))
        .collect();
    let Some(leaf) = entries.last().copied().filter(|leaf| leaf.id.is_some()) else {
        return entries;
    };
    let by_id: HashMap<&str, &Record> = entries
        .iter()
        .filter_map(|entry| Some((entry.id.as_deref()?, *entry)))
        .collect();
    let mut branch = Vec::new();
    let mut next = Some(leaf);
    while let Some(entry) = next
        && branch.len() < entries.len()
    {
        branch.push(entry);
        next = entry
            .parent_id
            .as_deref()
            .filter(|parent| !parent.is_empty())
            .and_then(|parent| by_id.get(parent).copied());
    }
    branch.reverse();
    branch
}

pub(super) fn codex_message<'a>(record: &'a Record, roles: &[&str]) -> Option<&'a str> {
    if record.kind.as_deref() != Some("response_item") {
        return None;
    }
    let payload = record.payload.as_ref()?;
    let role = payload.role.as_deref()?;
    (payload.kind.as_deref() == Some("message") && roles.contains(&role)).then_some(role)
}

pub(super) fn user_event(record: &Record) -> Option<&str> {
    let payload = record.payload.as_ref()?;
    (record.kind.as_deref() == Some("event_msg") && payload.kind.as_deref() == Some("user_message"))
        .then(|| payload.message.as_deref().unwrap_or_default())
}

/// The lines in which Codex repeats, as a response item, a prompt that its
/// turn also has as an event.
fn codex_repeats(records: &[Record]) -> HashSet<usize> {
    let mut repeats = HashSet::new();
    let mut said: HashSet<String> = HashSet::new();
    let mut responses: Vec<(usize, String, String)> = Vec::new();
    let mut finish = |said: &mut HashSet<String>, responses: &mut Vec<(usize, String, String)>| {
        let turns: HashSet<String> = responses
            .iter()
            .filter(|(_, _, text)| said.contains(text))
            .map(|(_, turn, _)| turn.clone())
            .collect();
        repeats.extend(
            responses
                .drain(..)
                .filter(|(_, turn, _)| turns.contains(turn))
                .map(|(index, _, _)| index),
        );
        said.clear();
    };
    for (index, record) in records.iter().enumerate() {
        if codex_message(record, &["assistant"]).is_some() {
            finish(&mut said, &mut responses);
        } else if let Some(message) = user_event(record) {
            let message = js::trim(message);
            if !message.is_empty() {
                said.insert(message.to_owned());
            }
        } else if codex_message(record, &["user"]).is_some() {
            let Some(payload) = &record.payload else {
                continue;
            };
            let turn = payload.turn.as_ref().and_then(|at| at["turn_id"].as_str());
            let text = text::of(payload.content.as_ref());
            if let Some(turn) = turn.filter(|turn| !js::trim(turn).is_empty())
                && !text.is_empty()
            {
                responses.push((index, turn.to_owned(), js::trim(&text).to_owned()));
            }
        }
    }
    finish(&mut said, &mut responses);
    repeats
}

struct Held {
    message: Message,
    /// A prompt as Codex's response items have it, which its event repeats.
    response: bool,
    number: usize,
}

struct Conversation {
    source: Source,
    /// How many of the latest messages are held.
    most: usize,
    held: Vec<Held>,
    first_user: Option<Held>,
    count: usize,
    numbered: usize,
    derived: Option<String>,
    bare: Option<String>,
    answered: bool,
}

impl Conversation {
    fn keep(&mut self, message: Message, title: &str, response: bool) {
        self.numbered += 1;
        if message.role == Role::User {
            if self.first_user.is_none() {
                self.first_user = Some(Held {
                    message: message.clone(),
                    response,
                    number: self.numbered,
                });
            }
            if self.derived.is_none() {
                self.derived = text::title(self.source, title);
                if self.bare.is_none() {
                    self.bare = text::title(self.source, &message.text);
                }
            }
        }
        self.answered |= message.role == Role::Assistant;
        self.count += 1;
        self.held.push(Held {
            message,
            response,
            number: self.numbered,
        });
        if self.held.len() > self.most {
            self.held.remove(0);
        }
    }

    /// Takes back the response item that says what the event `text` says.
    fn drop_response(&mut self, text: &str) {
        let wanted = js::trim(text);
        for index in (0..self.held.len()).rev() {
            let held = &self.held[index];
            if held.message.role == Role::Assistant {
                return;
            }
            if held.response && js::trim(&held.message.text) == wanted {
                if self.first_user.as_ref().map(|first| first.number) == Some(held.number) {
                    self.first_user = None;
                }
                self.held.remove(index);
                self.count -= 1;
                return;
            }
        }
    }

    /// Whether the turn has the event of this response item already.
    fn has_event(&self, text: &str) -> bool {
        let wanted = js::trim(text);
        self.held
            .iter()
            .rev()
            .take_while(|held| held.message.role != Role::Assistant)
            .any(|held| !held.response && js::trim(&held.message.text) == wanted)
    }
}

/// Which session file this is.
pub(super) struct About<'a> {
    pub source: Source,
    /// The file's name without its ending.
    pub file_name: &'a str,
    pub last_active: i64,
    /// How many of its latest messages the thread shows, its first apart.
    pub most: usize,
    /// Whether what Codex put before a prompt is left out. Its releases since
    /// 0.165 or earlier write no `user_message` event, by which upstream tells
    /// the prompt from the rest, and upstream then shows both.
    pub only_said: bool,
}

/// `dropped` is how many messages the reader let go of already.
pub(super) fn records(
    about: &About<'_>,
    records: &[Record],
    claude: &ClaudeFields,
    dropped: usize,
) -> Parsed {
    let source = about.source;
    if source == Source::ClaudeAgent && claude.custom_title.as_deref() == Some(COMPACTION) {
        return Parsed::Empty;
    }
    let fallback = DateTimeUtc::from_millis(about.last_active)
        .map(DateTimeUtc::format_iso)
        .unwrap_or_default();
    // Claude names its files after the session. Codex's names hold more, so
    // only what is in the file can be resumed.
    let mut session_id = match source {
        Source::Codex => String::new(),
        Source::Pi => records
            .iter()
            .find(|record| record.kind.as_deref() == Some("session"))
            .and_then(|record| not_blank(record.id.as_ref()))
            .unwrap_or_else(|| about.file_name.to_owned()),
        Source::ClaudeAgent => claude
            .session_id
            .clone()
            .unwrap_or_else(|| about.file_name.to_owned()),
    };
    let title = match source {
        Source::Pi => records
            .iter()
            .rev()
            .find(|record| record.kind.as_deref() == Some("session_info"))
            .and_then(|record| not_blank(record.name.as_ref())),
        _ => claude.title.clone(),
    };
    let mut model = claude.model.clone();
    let mut talk = Conversation {
        source,
        most: about.most,
        held: Vec::new(),
        first_user: None,
        count: 0,
        numbered: 0,
        derived: None,
        bare: None,
        answered: false,
    };
    let (mut synthetic_reply, mut model_reply, mut has_codex_id) = (false, false, false);
    match source {
        Source::Pi => {
            for record in pi_branch(records) {
                let Some(role) = is_pi_conversation(record) else {
                    continue;
                };
                let said = text::of(record.message.as_ref().and_then(|m| m.content.as_ref()));
                if said.is_empty() {
                    continue;
                }
                let message = Message {
                    role,
                    created_at: timestamp(record.timestamp.as_ref(), &fallback),
                    text: said.clone(),
                };
                talk.keep(message, &said, false);
            }
        }
        Source::ClaudeAgent => {
            for record in records {
                let Some(role) = claude_role(record).filter(|_| !hidden(record)) else {
                    continue;
                };
                let typed = claude_visible(record);
                if typed.text.is_empty() {
                    continue;
                }
                if role == Role::Assistant {
                    let by = record.message.as_ref().and_then(|m| m.model.as_deref());
                    if by.map(js::trim) == Some(SYNTHETIC) {
                        synthetic_reply = true;
                    } else {
                        model_reply = true;
                    }
                }
                let message = Message {
                    role,
                    created_at: timestamp(record.timestamp.as_ref(), &fallback),
                    text: typed.text,
                };
                talk.keep(message, &typed.title, false);
            }
        }
        Source::Codex => {
            let repeats = codex_repeats(records);
            for (index, record) in records.iter().enumerate() {
                let payload = record.payload.as_ref();
                if record.kind.as_deref() == Some("session_meta") {
                    let id = payload.and_then(|at| {
                        not_blank(at.id.as_ref()).or_else(|| not_blank(at.session_id.as_ref()))
                    });
                    if let Some(id) = id.filter(|_| !has_codex_id) {
                        session_id = id;
                        has_codex_id = true;
                    }
                    continue;
                }
                if record.kind.as_deref() == Some("turn_context")
                    && let Some(named) = payload.and_then(|at| not_blank(at.model.as_ref()))
                {
                    model = Some(named);
                    continue;
                }
                if let Some(said) = user_event(record) {
                    if js::trim(said).is_empty() {
                        continue;
                    }
                    talk.drop_response(said);
                    let message = Message {
                        role: Role::User,
                        created_at: timestamp(record.timestamp.as_ref(), &fallback),
                        text: said.to_owned(),
                    };
                    talk.keep(message, said, false);
                    continue;
                }
                let Some(role) = codex_message(record, &["user", "assistant"]) else {
                    continue;
                };
                let said = text::of(payload.and_then(|at| at.content.as_ref()));
                let user = role == "user";
                let is_context = || about.only_said && text::is_codex_context(&said);
                if said.is_empty()
                    || (user && (repeats.contains(&index) || talk.has_event(&said) || is_context()))
                {
                    continue;
                }
                let message = Message {
                    role: if user { Role::User } else { Role::Assistant },
                    created_at: timestamp(record.timestamp.as_ref(), &fallback),
                    text: said.clone(),
                };
                talk.keep(message, &said, user);
            }
        }
    }

    if talk.held.is_empty() && dropped == 0 {
        return Parsed::Empty;
    }
    let Some(first) = talk.first_user else {
        return Parsed::Unusable;
    };
    let claude_only = source == Source::ClaudeAgent;
    if js::trim(&session_id).is_empty()
        // A session of bare commands that no reply followed did nothing.
        || (claude_only && talk.derived.is_none() && !talk.answered)
        // Nor did one whose only replies are Claude Code's own errors.
        || (claude_only && dropped == 0 && synthetic_reply && !model_reply)
    {
        return Parsed::Unusable;
    }
    let first_kept = talk.held.iter().any(|held| held.number == first.number);
    let skip = match first_kept {
        true => 0,
        false => talk.held.len().saturating_sub(about.most - 1),
    };
    let mut messages: Vec<Message> = (!first_kept).then_some(first.message).into_iter().collect();
    messages.extend(talk.held.into_iter().skip(skip).map(|held| held.message));
    Parsed::Thread(Box::new(Thread {
        source,
        session_id,
        title: claude
            .custom_title
            .clone()
            .or(title)
            .or(talk.derived)
            .or(talk.bare)
            .unwrap_or_else(|| "Imported thread".to_owned()),
        model,
        created_at: messages
            .first()
            .map_or_else(|| fallback.clone(), |message| message.created_at.clone()),
        updated_at: fallback,
        omitted: (talk.count + dropped).saturating_sub(messages.len()),
        messages,
    }))
}

/// A whole file at once, as `parseAgentSessionTranscript` takes it. For the
/// tests, which compare it with upstream's.
#[cfg(test)]
pub(super) fn contents(about: &About<'_>, contents: &str) -> Parsed {
    let lines = contents.strip_suffix('\n').unwrap_or(contents);
    let records_of: Vec<Record> = lines
        .split('\n')
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(Record::decode)
        .collect();
    let mut claude = ClaudeFields::default();
    if about.source == Source::ClaudeAgent {
        records_of.iter().for_each(|record| claude.fold(record));
    }
    records(about, &records_of, &claude, 0)
}
