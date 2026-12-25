//! Links to threads as agents write and paste them
//! (`packages/shared/src/threadLinks.ts`), and the id a caller probably meant.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use talia_prims::js;

use crate::caller::Caller;

const V1_PREFIX: &str = "t3-thread://v1/";
const V2_PREFIX: &str = "t3-thread://v2/";
/// Upstream's hosted app, whose addresses are also written for ids that fit no
/// other link: every client reads those.
const HOSTED_APP: &str = "https://app.t3.codes";
/// Where a hosted app shows threads: upstream's, and the page of Talia Connect.
const HOSTED_THREADS: [&str; 2] = [
    "https://app.t3.codes/threads/",
    "https://app.talialabs.dev/threads/",
];
const DELEGATED_TASK_PREFIX: &str = "thread:delegated-task:";
/// The context id of an attached thread is its thread id behind this.
const ATTACHED_THREAD_PREFIX: &str = "thread_";

#[expect(clippy::expect_used, reason = "the patterns are constants")]
fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("a valid pattern")
}

static MARKUP: LazyLock<Regex> = LazyLock::new(|| pattern(r"[\[\]\\*_`~<&|$]"));
/// `UNFINISHED_DRIVE_PATH`: renderers keep escapes inside a drive path as they
/// are, so there a character is written as a reference.
static DRIVE_PATH: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|[^A-Za-z0-9_])[A-Za-z]:(?:[\\/]\S*)?$"));
static HOSTED_PATH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^([A-Za-z0-9_%-]+(?:\.+[A-Za-z0-9_%-]+)*)/([A-Za-z0-9_%-]+(?:\.+[A-Za-z0-9_%-]+)*)$")
});
/// A link inside other text.
static WRITTEN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?:t3-thread://v|https://app\.(?:t3\.codes|talialabs\.dev)/threads/)[^\s<>)]+")
});

/// `hostedSegment`.
fn hosted_segment(id: &str) -> String {
    let encoded = js::encode_uri_component(id).unwrap_or_else(|_| id.to_owned());
    encoded
        .chars()
        .map(|c| match c {
            '.' | '!' | '~' | '*' | '\'' | '(' | ')' => format!("%{:X}", u32::from(c)),
            c => c.to_string(),
        })
        .collect()
}

/// `hostedThreadLink`: the web address of a thread at `origin`.
fn hosted_link(origin: &str, environment_id: &str, thread_id: &str) -> String {
    let origin = url::Url::parse(origin).map_or_else(
        |_| "http://localhost".to_owned(),
        |url| url.origin().ascii_serialization(),
    );
    let (environment, thread) = (hosted_segment(environment_id), hosted_segment(thread_id));
    format!("{origin}/threads/{environment}/{thread}")
}

/// `threadLinkFor` (`McpInvocationContext.ts`): a client signed in from outside
/// cannot open a `t3-thread://` link, so it gets the thread's web address at the
/// origin it reached this server at, as upstream does where its hosted app may
/// not connect. A linked environment reads links as the agents here do.
pub(crate) fn thread_link_for(
    caller: &Caller,
    environment_id: &str,
    thread_id: &str,
    title: &str,
) -> String {
    if caller.outside().is_some_and(|client| !client.linked) {
        let origin = caller.origin.as_deref().unwrap_or_default();
        return hosted_link(origin, environment_id, thread_id);
    }
    thread_link(environment_id, thread_id, title)
}

fn unsafe_in_href(text: &str) -> bool {
    text.chars()
        .any(|c| js::is_js_whitespace(c) || c.is_control() || matches!(c, '<' | '>' | '\\'))
}

fn href(environment_id: &str, thread_id: &str) -> String {
    if environment_id.contains('/') || unsafe_in_href(environment_id) || unsafe_in_href(thread_id) {
        return hosted_link(HOSTED_APP, environment_id, thread_id);
    }
    format!("{V2_PREFIX}{environment_id}/{thread_id}")
}

/// A title as link text: on one line, its markup escaped.
fn label(title: &str) -> String {
    let words = title
        .split(js::is_js_whitespace)
        .filter(|it| !it.is_empty());
    let line = words.collect::<Vec<_>>().join(" ");
    MARKUP
        .replace_all(&line, |found: &Captures<'_>| {
            let character = &found[0];
            let start = found.get(0).map_or(0, |it| it.start());
            let word = line[..start].rfind(' ').map_or(0, |space| space + 1);
            if DRIVE_PATH.is_match(&line[word..start]) {
                format!("&#{};", u32::from(character.chars().next().unwrap_or(' ')))
            } else {
                format!("\\{character}")
            }
        })
        .into_owned()
}

/// `formatThreadLink`: a Markdown link, or an autolink for an empty title.
pub(crate) fn thread_link(environment_id: &str, thread_id: &str, title: &str) -> String {
    let href = href(environment_id, thread_id);
    match label(title) {
        label if label.is_empty() => format!("<{href}>"),
        label if href.contains(['(', ')']) => format!("[{label}](<{href}>)"),
        label => format!("[{label}]({href})"),
    }
}

/// `hasThreadLinks`.
pub(crate) fn has_thread_links(text: &str) -> bool {
    text.contains("t3-thread://v") || HOSTED_THREADS.iter().any(|it| text.contains(it))
}

fn id(text: &str) -> Option<String> {
    let text = js::trim(text);
    (!text.is_empty()).then(|| text.to_owned())
}

/// The threads of this environment a link names: its id as written, then
/// decoded.
fn linked(href: &str, environment_id: &str) -> Vec<String> {
    if let Some(path) = HOSTED_THREADS.iter().find_map(|it| href.strip_prefix(it)) {
        let Some(found) = HOSTED_PATH.captures(path) else {
            return Vec::new();
        };
        let part = |at: usize| {
            js::decode_uri_component(&found[at])
                .ok()
                .and_then(|it| id(&it))
        };
        return match (part(1), part(2)) {
            (Some(environment), Some(thread)) if environment == environment_id => vec![thread],
            _ => Vec::new(),
        };
    }
    let written = if let Some(path) = href.strip_prefix(V1_PREFIX) {
        id(path)
    } else {
        href.strip_prefix(V2_PREFIX)
            .and_then(|path| path.split_once('/'))
            .filter(|(environment, _)| js::trim(environment) == environment_id)
            .and_then(|(_, thread)| id(thread))
    };
    let Some(written) = written else {
        return Vec::new();
    };
    let decoded = js::decode_uri_component(&written).ok();
    let decoded = decoded.filter(|it| *it != written).and_then(|it| id(&it));
    std::iter::once(written).chain(decoded).collect()
}

/// `encodedDelegatedTaskId`.
fn encoded_delegated_task(thread_id: &str) -> Option<String> {
    let rest = thread_id.strip_prefix(DELEGATED_TASK_PREFIX)?;
    let encoded = js::encode_uri_component(rest).ok()?;
    (encoded != rest).then(|| format!("{DELEGATED_TASK_PREFIX}{encoded}"))
}

/// The stored id a delegated task's id with raw colons names
/// (`readableDelegatedTaskId`). For reads only: a partly encoded one stays
/// ambiguous.
pub(crate) fn readable_delegated_task(thread_id: &str) -> Option<String> {
    let rest = thread_id.strip_prefix(DELEGATED_TASK_PREFIX)?;
    (rest.contains(':') && !rest.contains('%'))
        .then(|| encoded_delegated_task(thread_id))
        .flatten()
}

fn suggested(thread_id: &str) -> Option<String> {
    let is_hash = thread_id.len() == 64
        && thread_id
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if is_hash {
        return Some(format!("mcp:launch:{thread_id}"));
    }
    if !thread_id.starts_with(DELEGATED_TASK_PREFIX) {
        return Some(format!("mcp:{thread_id}"));
    }
    encoded_delegated_task(thread_id)
}

/// Ids the caller may have meant, likely ones first (`candidateThreadIds`).
pub(crate) fn candidates(thread_id: &str, environment_id: &str) -> Vec<String> {
    if has_thread_links(thread_id) {
        let whole = linked(thread_id, environment_id);
        if !whole.is_empty() {
            return whole;
        }
        return WRITTEN
            .find_iter(thread_id)
            .flat_map(|found| linked(found.as_str(), environment_id))
            .collect();
    }
    let behind_prefix = thread_id
        .strip_prefix(ATTACHED_THREAD_PREFIX)
        .filter(|rest| !rest.is_empty());
    suggested(thread_id)
        .into_iter()
        .chain(
            behind_prefix
                .into_iter()
                .flat_map(|id| std::iter::once(id.to_owned()).chain(suggested(id))),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use axum::http::{HeaderMap, HeaderName};
    use serde_json::Value;

    use super::*;

    #[test]
    fn a_link_of_talia_connects_page_names_its_thread() {
        let link = "https://app.talialabs.dev/threads/here/thread%3A1";
        for text in [link.to_owned(), format!("See [it]({link}) and tell me.")] {
            assert!(has_thread_links(&text), "{text}");
            assert_eq!(candidates(&text, "here"), ["thread:1"], "{text}");
            assert!(candidates(&text, "elsewhere").is_empty(), "{text}");
        }
        assert!(!has_thread_links(
            "https://app.talialabs.dev.example/threads/here/thread%3A1"
        ));
    }

    #[test]
    fn a_web_link_is_upstreams_at_the_origin_of_the_request() {
        let cases = include_str!("../../../tests/fixtures/thread_links.json");
        let cases: Vec<Value> = serde_json::from_str(cases).unwrap();
        for case in cases {
            let mut headers = HeaderMap::new();
            for (name, value) in case["headers"].as_object().unwrap() {
                let name = HeaderName::try_from(name).unwrap();
                headers.insert(name, value.as_str().unwrap().parse().unwrap());
            }
            let origin = crate::http::origin(&headers).unwrap_or_default();
            let of = |key: &str| case[key].as_str().unwrap();
            let link = hosted_link(&origin, of("environmentId"), of("threadId"));
            assert_eq!(link, of("link"), "{case}");
        }
    }
}
