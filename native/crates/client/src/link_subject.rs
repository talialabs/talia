//! The comment or commit a pull request's link names, for its hover card
//! (`pullRequestLinkSubject`, `shared/pullRequestAnchor.ts`). Held against the web app's own code
//! by `tests/upstream/link_subject.mjs`.

use rune_markdown::{Event, Options, Parser, Tag, TagEnd};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::lenient;

/// `LINK_EXCERPT_LENGTH`, in the units JavaScript counts.
const EXCERPT: usize = 280;

/// What an address names beside the pull request itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Names {
    /// A commit, by its whole id in small letters.
    Commit(String),
    /// A comment or a review, by its anchor.
    Comment(String),
}

/// A comment as the card shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub author: String,
    pub at: String,
    /// What a review concluded: `approved`, `changes-requested` or `dismissed`.
    pub outcome: Option<&'static str>,
    pub excerpt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// Its first seven letters.
    pub id: String,
    pub headline: String,
    pub author: Option<String>,
    pub at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Subject {
    Comment(Comment),
    Commit(Commit),
}

/// What `address` names, where the card has to read the talk to show it.
#[must_use]
pub fn names(address: &str) -> Option<Names> {
    let url = Url::parse(address).ok()?;
    if let Some(commit) = commit(&url) {
        return Some(Names::Commit(commit));
    }
    let anchor = fragment(&url);
    let gitlab = merge_request(url.path()).is_some();
    let note = gitlab && anchor.strip_prefix("note_").is_some_and(digits);
    (note || timeline(&anchor)).then(|| Names::Comment(normal(&anchor)))
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// The fragment, percent-decoded; nothing where it cannot be.
fn fragment(url: &Url) -> String {
    let raw = url.fragment().unwrap_or_default();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digit = |one: Option<u8>| one.and_then(|one| char::from(one).to_digit(16));
        let (Some(high), Some(low)) = (digit(rest.next()), digit(rest.next())) else {
            return String::new();
        };
        bytes.push(u8::try_from(high * 16 + low).unwrap_or_default());
    }
    String::from_utf8(bytes).unwrap_or_default()
}

/// What follows the number of a GitLab merge request's path.
fn merge_request(path: &str) -> Option<&str> {
    let (_, rest) = path.split_once("/-/merge_requests/")?;
    let after = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    (after.len() < rest.len() && (after.is_empty() || after.starts_with('/'))).then_some(after)
}

/// `pullRequestLinkCommit`.
fn commit(url: &Url) -> Option<String> {
    let path = url.path();
    let id = if merge_request(path).is_some_and(|rest| {
        rest.eq_ignore_ascii_case("/diffs") || rest.eq_ignore_ascii_case("/diffs/")
    }) {
        url.query_pairs()
            .find(|(name, _)| name == "commit_id")
            .map(|(_, value)| value.into_owned())?
    } else {
        let lower = path.to_ascii_lowercase();
        let parts: Vec<&str> = lower
            .strip_suffix('/')
            .unwrap_or(&lower)
            .split('/')
            .collect();
        let [.., kind, number, tab, id] = parts.as_slice() else {
            return None;
        };
        let commits = matches!(*kind, "pull" | "pulls" | "pull-requests") && *tab == "commits";
        let changes = *kind == "pull" && *tab == "changes";
        if !(commits || changes) || !digits(number) {
            return None;
        }
        (*id).to_owned()
    };
    let whole = matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit());
    whole.then(|| id.to_ascii_lowercase())
}

/// The fragments that stand for something in a pull request's talk.
fn timeline(anchor: &str) -> bool {
    let lower = anchor.to_ascii_lowercase();
    let numbered = [
        "issuecomment-",
        "pullrequestreview-",
        "discussion_r",
        "r",
        "commitcomment-",
        "event-",
        "comment-",
    ];
    if numbered
        .iter()
        .any(|start| lower.strip_prefix(start).is_some_and(digits))
    {
        return true;
    }
    lower
        .strip_prefix("discussion-diff-")
        .is_some_and(|rest| diff_comment(rest).is_some())
}

/// The number of `<number>[L|R<line>[-L|R<line>]]`.
fn diff_comment(rest: &str) -> Option<&str> {
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (number, lines) = rest.split_at(end);
    let line = |text: &str| text.strip_prefix(['l', 'r']).is_some_and(digits);
    let lines_fit = lines.is_empty()
        || match lines.split_once('-') {
            Some((from, to)) => line(from) && line(to),
            None => line(lines),
        };
    (!number.is_empty() && lines_fit).then_some(number)
}

/// `normalizePullRequestCommentAnchor`.
fn normal(anchor: &str) -> String {
    let lower = anchor.to_lowercase();
    let comment = lower
        .strip_prefix("discussion-diff-")
        .or_else(|| lower.strip_prefix('r'))
        .and_then(diff_comment);
    match comment {
        Some(number) => format!("discussion_r{number}"),
        None => lower,
    }
}

fn anchor_of(address: Option<&str>) -> String {
    let url = address.and_then(|address| Url::parse(address).ok());
    normal(&url.as_ref().map(fragment).unwrap_or_default())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Actor {
    login: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Said {
    url: Option<String>,
    review_url: Option<String>,
    author: Option<Actor>,
    body: String,
    created_at: String,
    review_state: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Talked {
    #[serde(deserialize_with = "lenient::rows")]
    comments: Vec<Said>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Made {
    oid: String,
    message_headline: String,
    committed_date: String,
    #[serde(deserialize_with = "lenient::rows")]
    authors: Vec<Actor>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Activity {
    #[serde(deserialize_with = "lenient::rows")]
    comments: Vec<Said>,
    #[serde(deserialize_with = "lenient::rows")]
    review_threads: Vec<Talked>,
    #[serde(deserialize_with = "lenient::rows")]
    commits: Vec<Made>,
}

/// The named comment or commit in an answer of `pullRequests.activity`; `None` where it is not
/// there, and the card says what the pull request is.
#[must_use]
pub fn subject(address: &str, activity: &Value) -> Option<Subject> {
    let names = names(address)?;
    let activity = Activity::deserialize(activity).unwrap_or_default();
    let anchor = match names {
        Names::Commit(id) => {
            let commits = activity.commits.into_iter();
            let made = { commits }.find(|one| one.oid.eq_ignore_ascii_case(&id))?;
            return Some(Subject::Commit(Commit {
                id: made.oid.chars().take(7).collect(),
                headline: made.message_headline,
                author: made.authors.into_iter().next().map(|one| one.login),
                at: made.committed_date,
            }));
        }
        Names::Comment(anchor) => anchor,
    };
    let threaded = || activity.review_threads.iter().flat_map(|one| &one.comments);
    let matches = |url: Option<&str>, anchor: &str| anchor_of(url) == anchor;
    // A review with no words of its own stands for the first line comment it posted.
    let mut anchor = anchor;
    if anchor
        .strip_prefix("pullrequestreview-")
        .is_some_and(digits)
        && !activity
            .comments
            .iter()
            .any(|one| matches(one.url.as_deref(), &anchor))
    {
        let first = threaded()
            .filter(|one| one.url.is_some() && matches(one.review_url.as_deref(), &anchor))
            .min_by(|a, b| a.created_at.cmp(&b.created_at));
        if let Some(own) = first.map(|one| anchor_of(one.url.as_deref()))
            && !own.is_empty()
        {
            anchor = own;
        }
    }
    let comment = activity
        .comments
        .iter()
        .find(|one| matches(one.url.as_deref(), &anchor));
    let found = comment.or_else(|| threaded().find(|one| matches(one.url.as_deref(), &anchor)))?;
    Some(Subject::Comment(Comment {
        author: found
            .author
            .as_ref()
            .map_or_else(|| "ghost".to_owned(), |one| one.login.clone()),
        at: found.created_at.clone(),
        outcome: comment.and_then(|one| outcome(one.review_state.as_deref()?)),
        // The comment renders GitHub's emoji names, so its excerpt does too.
        excerpt: if on_github(address) {
            excerpt(&crate::emoji::markdown(&found.body))
        } else {
            excerpt(&found.body)
        },
    }))
}

fn outcome(state: &str) -> Option<&'static str> {
    match state.trim().to_lowercase().replace('_', "-").as_str() {
        "approved" => Some("approved"),
        "changes-requested" => Some("changes-requested"),
        "dismissed" => Some("dismissed"),
        _ => None,
    }
}

fn on_github(address: &str) -> bool {
    let host = url::Url::parse(address).ok();
    let host = host.as_ref().and_then(url::Url::host_str);
    host.and_then(crate::starts::pull::forge_of_domain) == Some("github")
}

/// The words of a comment on one line, without its marks and code blocks (`markdownExcerpt`).
#[must_use]
pub fn excerpt(body: &str) -> Option<String> {
    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM;
    let mut words = String::new();
    // Inside a code block or a footnote's words.
    let mut hidden = 0_usize;
    for event in Parser::new_ext(body, options) {
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::FootnoteDefinition(_) | Tag::Image { .. }) => {
                hidden += 1;
                words.push(' ');
            }
            Event::End(TagEnd::CodeBlock | TagEnd::FootnoteDefinition | TagEnd::Image) => {
                hidden = hidden.saturating_sub(1);
                words.push(' ');
            }
            _ if hidden > 0 => {}
            Event::Text(text) | Event::Code(text) => words.push_str(&text),
            Event::Html(html) | Event::InlineHtml(html) => strip_tags(&html, &mut words),
            Event::TaskListMarker(done) => words.push_str(if done { "[x] " } else { "[ ] " }),
            Event::SoftBreak | Event::HardBreak | Event::Rule => words.push(' '),
            // What stands inside a line does not part the words around it.
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. })
            | Event::End(
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link,
            ) => {}
            Event::Start(_) | Event::End(_) => words.push(' '),
            _ => {}
        }
    }
    let words: Vec<&str> = words.split_whitespace().collect();
    let text = words.join(" ");
    if text.is_empty() {
        return None;
    }
    Some(cut(text))
}

/// The text between the tags of raw HTML. Tags that stand in a line do not part the words.
fn strip_tags(html: &str, words: &mut String) {
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        words.push_str(&rest[..at]);
        rest = &rest[at..];
        let close = if rest.starts_with("<!--") { "-->" } else { ">" };
        let Some(end) = rest.find(close) else {
            return;
        };
        let name: String = rest[1..]
            .trim_start_matches('/')
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        let inline = [
            "a", "abbr", "b", "code", "em", "i", "kbd", "span", "strong", "sub", "sup",
        ];
        if close == ">" && !inline.contains(&name.to_ascii_lowercase().as_str()) {
            words.push(' ');
        }
        rest = &rest[end + close.len()..];
    }
    words.push_str(rest);
}

/// At most [`EXCERPT`] units with the dots, not parting a joined emoji or an accent from its
/// letter. The web app cuts between whole graphemes, which differs for rarer scripts.
fn cut(text: String) -> String {
    if text.encode_utf16().count() <= EXCERPT {
        return text;
    }
    let letters: Vec<char> = text.chars().collect();
    let mut units = 0;
    let mut end = 0;
    for letter in &letters {
        units += letter.len_utf16();
        if units > EXCERPT - 1 {
            break;
        }
        end += 1;
    }
    let joins = |c: char| matches!(c, '\u{200d}' | '\u{300}'..='\u{36f}' | '\u{fe00}'..='\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}');
    while end > 0 && (joins(letters[end]) || letters[end - 1] == '\u{200d}') {
        end -= 1;
    }
    let kept: String = letters[..end].iter().collect();
    format!("{}…", kept.trim_end())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn a_comment_or_commit_is_found_as_the_web_app_finds_it() {
        let text = include_str!("../tests/upstream/expected/link-subject.json");
        let expected: Value = serde_json::from_str(text).unwrap();
        let mut wrong = Vec::new();
        for case in expected["cases"].as_array().unwrap() {
            let url = case["url"].as_str().unwrap();
            let got = match subject(url, &expected["activity"]) {
                None => Value::Null,
                Some(Subject::Comment(one)) => json!({
                    "kind": "comment", "author": one.author, "createdAt": one.at,
                    "outcome": one.outcome, "excerpt": one.excerpt,
                }),
                Some(Subject::Commit(one)) => json!({
                    "kind": "commit", "oid": one.id, "headline": one.headline,
                }),
            };
            if got != case["subject"] {
                wrong.push(format!("{url}: {got} instead of {}", case["subject"]));
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }
}
