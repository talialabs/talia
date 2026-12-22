//! A conversation as the title model reads it (`threadTitleContext.ts`), with
//! the two readers it needs: quotes of the assistant
//! (`assistantCitations.ts`) and voice recordings (`speech.ts`).

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;
use talia_prims::js;

use super::prompt::head;

pub(super) const VOICE_MESSAGE: &str = "voice message (not transcribed)";
const MAX_CONTEXT: usize = 8_000;
const MAX_MESSAGE: usize = 2_000;
const MIN_LATER_USER_MESSAGE: usize = 160;
const OMITTED: &str = "[Earlier content truncated]\n\n";
const TRUNCATED: &str = "\n[Content truncated]\n";
const ATTACHMENT_ONLY: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";
/// `MAX_CITATION_HREF_LENGTH`
const MAX_HREF: usize = 9 * (8_000 + 8_000 + 3 * 4_096 + 2 * 32) + 1_000;
const HREF_PREFIX: &str = "t3-citation://v1/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    System,
    Reasoning,
}

/// One message, as far as a title cares.
#[derive(Clone, Debug)]
pub struct Message {
    pub role: Role,
    pub text: String,
    /// The attachments as stored.
    pub attachments: Vec<Value>,
    /// The server wrote it for the agent (`createdBy` "agent" from "server").
    pub automated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    pub message: String,
    pub attachments: Vec<Value>,
}

/// `isAttachmentOnlyBootstrapPrompt`
pub(super) fn is_attachment_only(text: &str) -> bool {
    let rest = match text.get(.."ultrathink:".len()) {
        Some(start) if start.eq_ignore_ascii_case("ultrathink:") => {
            js::trim_start(&text[start.len()..])
        }
        _ => text,
    };
    rest == ATTACHMENT_ONLY
}

/// `limitTitleMessage`: the start and the end of a long text.
pub(super) fn limit_title_message(text: &str, budget: usize) -> Cow<'_, str> {
    if js::utf16_len(text) <= budget {
        return Cow::Borrowed(text);
    }
    let marker = TRUNCATED.len();
    if budget <= marker {
        return Cow::Borrowed("");
    }
    let available = budget - marker;
    let front = available.div_ceil(2);
    Cow::Owned(format!(
        "{}{TRUNCATED}{}",
        head(text, front),
        tail(text, available - front)
    ))
}

/// The longest end of at most `units` UTF-16 units that cuts no character.
fn tail(text: &str, units: usize) -> &str {
    let mut length = 0;
    for (index, c) in text.char_indices().rev() {
        length += c.len_utf16();
        if length > units {
            return &text[index + c.len_utf8()..];
        }
    }
    text
}

/// `formatThreadTitleContext`: what matters most of a long conversation, within
/// 8000 units, and the attachments that go with it.
#[must_use]
pub fn format(messages: &[Message]) -> Context {
    let sections: Vec<Section<'_>> = messages
        .iter()
        .enumerate()
        .filter_map(|(index, source)| Section::of(index, source))
        .collect();
    let mut picked = Picked {
        texts: HashMap::new(),
        remaining: MAX_CONTEXT - OMITTED.len(),
    };

    let first_user = sections.iter().find(|s| s.role == Role::User);
    if let Some(first) = first_user {
        picked.add(first, MAX_MESSAGE);
    }
    let later: Vec<&Section<'_>> = sections
        .iter()
        .filter(|s| s.role == Role::User && first_user.is_none_or(|f| f.index != s.index))
        .collect();
    // The user's messages share the room evenly, so that a long run of detailed
    // requests keeps its oldest ones.
    let share =
        (picked.remaining.saturating_sub(2_000) / later.len().max(1)).max(MIN_LATER_USER_MESSAGE);
    for section in later.iter().rev() {
        let budget = MAX_MESSAGE
            .min(share)
            .min(picked.remaining.saturating_sub(2_000));
        picked.add(section, budget);
    }
    for section in sections.iter().rev().filter(|s| s.role == Role::Assistant) {
        picked.add(section, MAX_MESSAGE);
    }
    for role in [Role::User, Role::Assistant] {
        for section in sections.iter().rev().filter(|s| s.role == role) {
            picked.expand(section);
        }
    }

    let retained: Vec<&Section<'_>> = sections
        .iter()
        .filter(|s| picked.texts.contains_key(&s.index))
        .collect();
    let truncated = retained
        .iter()
        .any(|s| picked.texts.get(&s.index) != Some(&format!("{}{}", s.prefix, s.contents)));
    let text = retained
        .iter()
        .filter_map(|s| picked.texts.get(&s.index).map(String::as_str))
        .collect::<Vec<_>>()
        .join("\n\n");
    let marker = if truncated || retained.len() < sections.len() {
        OMITTED
    } else {
        ""
    };

    let first = first_user.and_then(|s| s.attachments.first());
    let recent: Vec<&Value> = retained
        .iter()
        .flat_map(|s| s.attachments)
        .filter(|a| first.is_none_or(|first| a["id"] != first["id"]))
        .collect();
    let keep = if first.is_some() { 3 } else { 4 };
    let recent = recent.iter().skip(recent.len().saturating_sub(keep));
    Context {
        message: format!("{marker}{text}"),
        attachments: first.into_iter().chain(recent.copied()).cloned().collect(),
    }
}

struct Section<'a> {
    index: usize,
    role: Role,
    prefix: &'static str,
    /// The text and the names of the attachments.
    contents: String,
    attachments: &'a [Value],
}

impl<'a> Section<'a> {
    fn of(index: usize, source: &'a Message) -> Option<Self> {
        let text = if is_attachment_only(&source.text) {
            ""
        } else {
            &source.text
        };
        let prefix = match source.role {
            Role::User => "USER:\n",
            Role::Assistant => "ASSISTANT:\n",
            // A thinking trace dwarfs the answer and names nothing.
            Role::System | Role::Reasoning => return None,
        };
        let compaction = source.role == Role::User
            && source.attachments.is_empty()
            && js::to_lower_case(js::trim(text)) == "/compact";
        let automated = source.role == Role::User && source.automated;
        if compaction || automated || (js::trim(text).is_empty() && source.attachments.is_empty()) {
            return None;
        }
        let plain = plain_text(text);
        let names = source
            .attachments
            .iter()
            .map(|attachment| {
                if is_voice_message(attachment) {
                    VOICE_MESSAGE
                } else {
                    attachment["name"].as_str().unwrap_or_default()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let mut contents = js::trim(&plain).to_owned();
        if !names.is_empty() {
            if !contents.is_empty() {
                contents.push('\n');
            }
            contents.push_str("[Attachments: ");
            contents.push_str(&names);
            contents.push(']');
        }
        Some(Self {
            index,
            role: source.role,
            prefix,
            contents,
            attachments: &source.attachments,
        })
    }
}

struct Picked {
    texts: HashMap<usize, String>,
    remaining: usize,
}

impl Picked {
    fn add(&mut self, section: &Section<'_>, budget: usize) {
        if self.texts.contains_key(&section.index) {
            return;
        }
        let limit = budget
            .min(self.remaining)
            .saturating_sub(section.prefix.len() + 2);
        if limit <= TRUNCATED.len() {
            return;
        }
        let contents = limit_title_message(&section.contents, limit);
        if contents.is_empty() {
            return;
        }
        let text = format!("{}{contents}", section.prefix);
        self.remaining = self.remaining.saturating_sub(js::utf16_len(&text) + 2);
        self.texts.insert(section.index, text);
    }

    /// Gives a picked message the room that is left.
    fn expand(&mut self, section: &Section<'_>) {
        let Some(previous) = self.texts.get(&section.index) else {
            return;
        };
        let previous = js::utf16_len(previous);
        let budget = (previous + self.remaining).saturating_sub(section.prefix.len());
        let expanded = format!(
            "{}{}",
            section.prefix,
            limit_title_message(&section.contents, budget)
        );
        self.remaining = (self.remaining + previous).saturating_sub(js::utf16_len(&expanded));
        self.texts.insert(section.index, expanded);
    }
}

/// `assistantCitationsToPlainText`
fn plain_text(prompt: &str) -> Cow<'_, str> {
    // What JavaScript's `\s` matches.
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            "\\[Assistant quote\\]\\((t3-citation://v1/[^\\t\\n\\x0B\\x0C\\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff})]+)\\)",
        )
        .expect("a pattern")
    });
    LINK.replace_all(prompt, |found: &Captures<'_>| {
        citation(&found[1]).unwrap_or_else(|| found[0].to_owned())
    })
}

/// The quoted words and the comment of a link that `parseAssistantCitationHref`
/// accepts.
fn citation(href: &str) -> Option<String> {
    if !href.starts_with(HREF_PREFIX) || js::utf16_len(href) > MAX_HREF {
        return None;
    }
    let url = url::Url::parse(href).ok()?;
    let parts: Vec<&str> = href[HREF_PREFIX.len()..]
        .split('?')
        .next()?
        .split('/')
        .collect();
    if url.scheme() != "t3-citation"
        || url.host_str() != Some("v1")
        || parts.len() != 3
        || !url.username().is_empty()
        || url.password().is_some_and(|p| !p.is_empty())
        || url.port().is_some()
        || url.fragment().is_some_and(|f| !f.is_empty())
    {
        return None;
    }
    let pairs: Vec<(Cow<'_, str>, Cow<'_, str>)> = url.query_pairs().collect();
    let count = |key: &str| pairs.iter().filter(|(name, _)| name == key).count();
    let one = |key: &'static str| first_value(&pairs, key);
    let required = ["text", "start", "end", "prefix", "suffix"];
    let comment = one("comment");
    if pairs.len() != required.len() + usize::from(comment.is_some())
        || required.iter().any(|key| count(key) != 1)
    {
        return None;
    }
    let number = |key: &'static str| {
        let text = one(key)?;
        let digits = (1..=16).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit());
        let value: u64 = digits.then(|| text.parse().ok()).flatten()?;
        (value <= 9_007_199_254_740_991).then_some(value)
    };
    let (start, end) = (number("start")?, number("end")?);
    for part in parts {
        let id = js::decode_uri_component(part).ok()?;
        let id = js::trim(&id);
        if id.is_empty() || js::utf16_len(id) > 4_096 {
            return None;
        }
    }
    let text = one("text")?;
    let fits = |value: &str, limit: usize| js::utf16_len(value) <= limit;
    if js::trim(text).is_empty()
        || !fits(text, 8_000)
        || !comment.is_none_or(|c| fits(c, 8_000))
        || !fits(one("prefix")?, 32)
        || !fits(one("suffix")?, 32)
        || end <= start
    {
        return None;
    }
    Some(match comment {
        Some(comment) => format!("{text}\nComment: {comment}"),
        None => text.to_owned(),
    })
}

fn first_value<'a>(pairs: &'a [(Cow<'_, str>, Cow<'_, str>)], key: &str) -> Option<&'a str> {
    let found = pairs.iter().find(|(name, _)| name == key);
    found.map(|(_, value)| value.as_ref())
}

/// Whether `voiceMessageDuration` names a length for the file.
fn is_voice_message(attachment: &Value) -> bool {
    static M4A: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^recording-[0-9]{13}-[1-9][0-9]{0,8}ms\.m4a$").expect("a pattern")
    });
    static WAV: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:Voice(?: [1-9][0-9]*)?|recording-[0-9]{13})\.wav$").expect("a pattern")
    });
    let name = attachment["name"].as_str().unwrap_or_default();
    let mime = attachment["mimeType"].as_str().unwrap_or_default();
    let size = attachment
        .get("fullSizeBytes")
        .unwrap_or(&attachment["sizeBytes"])
        .as_u64()
        .unwrap_or_default();
    if name.ends_with(".m4a") {
        return size > 0 && (mime.is_empty() || mime == "audio/mp4") && M4A.is_match(name);
    }
    (mime.is_empty() || mime == "audio/wav")
        && WAV.is_match(name)
        && size > 44
        && size.is_multiple_of(2)
}
