//! An agent's request for a secret (the web app's `secretRequest.ts`).
//!
//! What a person types into one goes into one request, [`METHOD`], and nowhere else: nothing here
//! keeps it, and a [`crate::Call`] of that method does not print what it carries.

use serde_json::{Map, Value, json};
use url::Url;

use crate::wire::TurnItem;

/// Answers the card.
pub const METHOD: &str = "secrets.answerRequest";

/// Why an answer was not taken, in the web app's words (`SECRET_REQUEST_FAILURE_MESSAGES`). The
/// server sends a reason and no sentence. `None` for a reason this app does not know.
#[must_use]
pub fn failure(refusal: &str) -> Option<String> {
    let error: Value = serde_json::from_str(refusal).ok()?;
    let said = match error["reason"].as_str()? {
        "load_failed" => "Could not load the secret request.",
        "not_found" => "This secret request no longer exists.",
        "already_answered" => "This secret request was already answered.",
        "fields_mismatch" => {
            "This request asks for different values. Update the app and try again."
        }
        "agent_stopped" => "The agent that asked has stopped, so this secret can't be used.",
        "store_failed" => "Could not store the secret.",
        "reference_unreadable" => match error["provider"].as_str() {
            Some(provider) => {
                return Some(format!(
                    "Could not read the secret from the secret provider \"{provider}\". Unlock it \
                     and try again, or enter the value."
                ));
            }
            None => "Could not read the secret from the secret provider.",
        },
        "record_failed" => "Saved the secret, but could not update the request.",
        _ => return None,
    };
    Some(said.to_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// The thread that asked, which the answer names.
    pub thread: String,
    pub label: String,
    pub reason: String,
    pub url: Option<String>,
    pub inputs: Vec<Input>,
    /// It asks for named values, not for one.
    pub named: bool,
    /// The agent's commands may read what is saved.
    pub file: bool,
    pub state: State,
    /// It is a row of the thread this one was forked from: only there can it be answered.
    pub elsewhere: bool,
}

/// One field of the card.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    /// The name its value goes under; empty for a request of one value.
    pub key: String,
    pub label: String,
    pub placeholder: String,
    /// Masked, with a button to show it.
    pub secret: bool,
    pub optional: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Saved,
    Declined,
    /// The run ended, or nobody answered in time.
    Ended,
}

impl State {
    /// Of an answered card, the words after its label.
    #[must_use]
    pub fn outcome(self) -> &'static str {
        match self {
            Self::Pending => "waiting for an answer in the original thread",
            Self::Saved => "saved securely and kept private",
            Self::Declined => "declined",
            Self::Ended => "request ended",
        }
    }
}

/// `None` for a status this app does not know.
pub(crate) fn read(item: &mut TurnItem, local: bool) -> Option<Request> {
    let state = match item.secret_status.as_deref()? {
        "pending" => State::Pending,
        "saved" => State::Saved,
        "declined" => State::Declined,
        "cancelled" => State::Ended,
        _ => return None,
    };
    // A label cannot build lines of its own on the card.
    let label = crate::one_line(&item.label.take().unwrap_or_default());
    let named = item.fields.is_array();
    let word = |field: &Value, name: &str| field[name].as_str().unwrap_or_default().to_owned();
    let inputs = match item.fields.as_array() {
        Some(fields) => fields
            .iter()
            .map(|field| {
                let optional = field["optional"].as_bool() == Some(true);
                let mut label = word(field, "label");
                if optional {
                    label.push_str(" (optional)");
                }
                Input {
                    key: word(field, "name"),
                    label,
                    placeholder: word(field, "placeholder"),
                    secret: field["secret"].as_bool() != Some(false),
                    optional,
                }
            })
            .collect(),
        None => vec![Input {
            key: String::new(),
            label: label.clone(),
            placeholder: (item.placeholder.take()).unwrap_or_else(|| "Paste the secret".to_owned()),
            secret: true,
            optional: false,
        }],
    };
    Some(Request {
        thread: std::mem::take(&mut item.thread_id),
        label,
        reason: item.reason.take().unwrap_or_default(),
        url: item.url.take(),
        inputs,
        named,
        file: item.delivery.as_deref() == Some("file"),
        state,
        elsewhere: !local,
    })
}

impl Request {
    /// Whether the card can be answered here.
    #[must_use]
    pub fn open(&self) -> bool {
        self.state == State::Pending && !self.elsewhere
    }

    #[must_use]
    pub fn privacy_label(&self) -> &'static str {
        match self.file {
            true => "Agent access for 24h",
            false => "Hidden from agent",
        }
    }

    #[must_use]
    pub fn privacy_note(&self) -> &'static str {
        match (self.file, self.named) {
            (false, _) => "Stored securely, never shown to the agent",
            (true, false) => {
                "Kept out of chat, in a private file this agent's commands can read for 24 hours"
            }
            (true, true) => {
                "Kept out of chat, in private files this agent's commands can read for 24 hours"
            }
        }
    }

    /// The name of a variable the one value is for, which the field repeats in front of it.
    #[must_use]
    pub fn prefix(&self) -> Option<&str> {
        let name = |c: char| c.is_ascii_uppercase() || c == '_';
        let is_name = !self.named
            && self.label.len() <= 48
            && self.label.starts_with(name)
            && self.label.chars().all(|c| name(c) || c.is_ascii_digit());
        is_name.then_some(self.label.as_str())
    }

    /// Whether what is typed (one string per input) can be saved.
    #[must_use]
    pub fn complete<'a>(&self, typed: impl Iterator<Item = &'a str>) -> bool {
        let mut any = false;
        let mut given = 0;
        for (input, value) in self.inputs.iter().zip(typed) {
            given += 1;
            match value.trim().is_empty() {
                false => any = true,
                true if !input.optional => return false,
                true => {}
            }
        }
        any && given == self.inputs.len()
    }

    /// The payload that saves what is typed, one string per input. `None` until
    /// [`Request::complete`].
    #[must_use]
    pub fn save<'a>(
        &self,
        item: &str,
        typed: impl Iterator<Item = &'a str> + Clone,
    ) -> Option<Value> {
        if !self.complete(typed.clone()) {
            return None;
        }
        let mut given = (self.inputs.iter().zip(typed))
            .map(|(input, value)| (input.key.as_str(), value.trim()))
            .filter(|(_, value)| !value.is_empty());
        let answer = match self.named {
            true => {
                let values: Map<String, Value> = given
                    .map(|(key, value)| (key.to_owned(), value.into()))
                    .collect();
                json!({"type": "save", "values": values})
            }
            false => json!({"type": "save", "secret": given.next()?.1}),
        };
        Some(self.payload(item, answer))
    }

    #[must_use]
    pub fn decline(&self, item: &str) -> Value {
        self.payload(item, json!({"type": "decline"}))
    }

    fn payload(&self, item: &str, answer: Value) -> Value {
        let mut payload = json!({"threadId": self.thread, "turnItemId": item});
        payload["answer"] = answer;
        payload
    }

    /// The reason, split around the page the card links to.
    #[must_use]
    pub fn reason_parts(&self) -> ReasonParts {
        let reason = self.reason.trim();
        let links = links(reason);
        let first = links.first().map(|link| link.href.as_str());
        let one = first.filter(|first| links.iter().all(|link| link.href == *first));
        let Some(link) = self.url.as_deref().or(one).and_then(page) else {
            return ReasonParts {
                before: reason.to_owned(),
                link: None,
                after: String::new(),
            };
        };
        let parts = |before: String, after: String| ReasonParts {
            before,
            after,
            link: Some(PageLink {
                href: link.href.clone(),
                host: link.host.clone(),
            }),
        };
        // A link that is the label of another is not the one to replace.
        let span = links
            .iter()
            .find(|one| one.href == link.href && !reason[one.end..].starts_with("]("));
        let Some(span) = span else {
            let mut before = reason.to_owned();
            if !before.is_empty() {
                before.push(' ');
            }
            return parts(before, String::new());
        };
        let before = &reason[..span.start];
        let after = &reason[span.end..];
        if span.markdown
            && let Some(open) = before.rfind('[')
        {
            // A label that says more than where the link goes stays, with the link in brackets.
            let label = &before[open + 1..];
            let prefix = &before[..open];
            let says = !label.is_empty()
                && label.to_lowercase() != link.host
                && page(label).map(|page| page.href) != Some(link.href.clone());
            return match says {
                true => parts(format!("{prefix}{label} ("), format!("){after}")),
                false => parts(prefix.to_owned(), after.to_owned()),
            };
        }
        parts(before.to_owned(), after.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasonParts {
    pub before: String,
    pub link: Option<PageLink>,
    pub after: String,
}

/// The page a card may open: http or https with a host, which the card names before the press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageLink {
    pub href: String,
    pub host: String,
}

fn page(link: &str) -> Option<PageLink> {
    let url = Url::parse(link).ok()?;
    let host = url.host_str().filter(|host| !host.is_empty())?;
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    matches!(url.scheme(), "http" | "https").then(|| PageLink {
        href: url.to_string(),
        host,
    })
}

/// A link in a reason: the bytes it takes there, and where it goes.
struct Found {
    start: usize,
    end: usize,
    href: String,
    /// The target of a markdown link.
    markdown: bool,
}

fn scheme(text: &str) -> usize {
    let starts = |scheme: &str| {
        let head = text.as_bytes().get(..scheme.len());
        head.is_some_and(|head| head.eq_ignore_ascii_case(scheme.as_bytes()))
    };
    match () {
        () if starts("https://") => 8,
        () if starts("http://") => 7,
        () => 0,
    }
}

/// Backticks, angle brackets and markdown targets keep their exact text; a bare link drops the
/// punctuation of the sentence.
fn links(reason: &str) -> Vec<Found> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < reason.len() {
        let rest = &reason[at..];
        let next = enclosed(rest, "`", '`')
            .or_else(|| enclosed(rest, "<", '>'))
            .map(|(link, end)| (link.to_owned(), end, false))
            .or_else(|| target(rest).map(|(link, end)| (link.to_owned(), end, true)))
            .or_else(|| {
                let link = bare(rest, &reason[..at])?;
                Some((link.to_owned(), link.len(), false))
            });
        let Some((link, length, markdown)) = next else {
            at += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        };
        let href = page(&link).map_or(link, |page| page.href);
        found.push(Found {
            start: at,
            end: at + length,
            href,
            markdown,
        });
        at += length;
    }
    found
}

/// `` `link` `` and `<link>`: the link and the length of the whole.
fn enclosed<'a>(rest: &'a str, open: &str, close: char) -> Option<(&'a str, usize)> {
    let rest = rest.strip_prefix(open)?;
    let head = scheme(rest);
    let end = rest.find(|c: char| c == close || c.is_whitespace())?;
    let closed = head > 0 && end > head && rest[end..].starts_with(close);
    closed.then(|| (&rest[..end], open.len() + end + close.len_utf8()))
}

/// `](link)`, with brackets in the link that close again.
fn target(rest: &str) -> Option<(&str, usize)> {
    let rest = rest.strip_prefix("](")?;
    let head = scheme(rest);
    let mut inside = false;
    for (at, c) in rest.char_indices() {
        match c {
            _ if c.is_whitespace() => return None,
            '(' if inside => return None,
            '(' => inside = true,
            ')' if inside => inside = false,
            ')' => return (head > 0 && at > head).then(|| (&rest[..at], at + 3)),
            _ => {}
        }
    }
    None
}

fn bare<'a>(rest: &'a str, before: &str) -> Option<&'a str> {
    let head = scheme(rest);
    if head == 0 {
        return None;
    }
    let plain = |c: char| !c.is_whitespace() && !"<>\"'`[]".contains(c);
    let mut end = head;
    while let Some(c) = rest[end..].chars().next() {
        if plain(c) {
            end += c.len_utf8();
            continue;
        }
        // `[..]` of plain characters is part of a link.
        let Some(inner) = rest[end..].strip_prefix('[') else {
            break;
        };
        match inner.find(|c| !plain(c)) {
            Some(close) if inner[close..].starts_with(']') => end += close + 2,
            _ => break,
        }
    }
    if end == head {
        return None;
    }
    let mut link = punctuation(&rest[..end]);
    loop {
        let next = emphasis(link, before);
        if next == link {
            return Some(link);
        }
        link = next;
    }
}

/// Without the punctuation at its end; a `)` stays where the link opened a `(`.
fn punctuation(link: &str) -> &str {
    let count = |of: char| link.chars().filter(|c| *c == of).count();
    let mut closers = count(')').saturating_sub(count('('));
    let mut link = link;
    while let Some(last) = link.chars().last() {
        if !".,;:!?)".contains(last) {
            break;
        }
        if last == ')' {
            if closers == 0 {
                break;
            }
            closers -= 1;
        }
        link = &link[..link.len() - 1];
    }
    link
}

/// Without a `*` or `_` run at its end that closes what the text before it opened.
fn emphasis<'a>(link: &'a str, before: &str) -> &'a str {
    let Some(mark) = link.chars().last().filter(|c| matches!(c, '*' | '_')) else {
        return link;
    };
    let length = link.chars().rev().take_while(|c| *c == mark).count().min(3);
    let run = &link[link.len() - length..];
    let opens = |at: usize| {
        let ahead = before[..at].chars().last();
        ahead.is_none_or(|c| c.is_whitespace() || "(*_".contains(c))
    };
    let openers = before.match_indices(run).filter(|(at, _)| {
        let after = before[at + length..].chars().next();
        opens(*at) && after.is_none_or(|c| !c.is_whitespace())
    });
    let opener = openers.last();
    let Some((opener, _)) = opener else {
        return link;
    };
    let since = &before[opener + length..];
    let closed = since.match_indices(run).any(|(at, _)| {
        let ahead = since[..at].chars().last();
        let after = since[at + length..].chars().next();
        ahead.is_some_and(|c| !c.is_whitespace())
            && after.is_none_or(|c| c.is_whitespace() || ".,;:!?)".contains(c))
    });
    match closed {
        true => link,
        false => punctuation(&link[..link.len() - length]),
    }
}

#[cfg(test)]
mod tests;
