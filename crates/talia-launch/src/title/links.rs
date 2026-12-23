//! `ThreadTitleLinks.ts`: what the pull requests and issues a message links
//! say, for the title prompt. Somebody else wrote it, so it goes in as data,
//! cut short.

use std::collections::HashSet;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use talia_kernel::LinkSubjects;
use url::Url;

use super::prompt::head;

const MAX_LINKS: usize = 2;
const MAX_LINKED_TITLE: usize = 300;
const MAX_LINKED_BODY: usize = 1_200;
/// For one lookup. The two run at once, so this is all a title waits.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(3);

#[allow(clippy::expect_used)]
fn regex(source: &str) -> Regex {
    Regex::new(source).expect("a pattern")
}

/// An `https:` address up to white space or a mark that wraps one.
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        r"(?i-u:https)://[^<>|\x22')\]`",
        r"\t\n\x0B\x0C\r \u{A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}]+"
    ))
});
/// `SCRIPT_PUNCTUATION`: the marks of scripts that write no space around them.
static SCRIPT_MARK: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^[\p{P}\p{S}&&[\x{3000}-\x{303F}\x{FF00}-\x{FFEF}\x{060C}\x{061B}\x{061F}\x{06D4}]]")
});

/// An address as written, without what of the sentence clung to it.
fn address(written: &str) -> &str {
    const SCHEME: usize = "https://".len();
    let mut cut = written;
    // A full-width dot in a host reads as a dot, so only what follows the host
    // is cut at such a mark.
    if let Some(host) = written[SCHEME..].find(['/', '\\', '?', '#']) {
        let after = &written[SCHEME + host..];
        let other = after.find(|c: char| !('!'..='~').contains(&c));
        if let Some(at) = other.filter(|at| *at > 0 && SCRIPT_MARK.is_match(&after[*at..])) {
            cut = &written[..SCHEME + host + at];
        }
    }
    cut.trim_end_matches(['.', ',', ':', ';', '!', '?', '*'])
}

#[derive(Serialize)]
struct Summary<'a> {
    title: &'a str,
    body: &'a str,
}

/// The first two links of `message` that can be read, each with what it says.
/// `None` without any.
pub async fn resolve(subjects: &dyn LinkSubjects, cwd: &str, message: &str) -> Option<String> {
    let mut seen = HashSet::new();
    let mut links = Vec::new();
    for found in ADDRESS.find_iter(message) {
        let Ok(mut url) = Url::parse(address(found.as_str())) else {
            continue;
        };
        url.set_fragment(None);
        url.set_query(None);
        let url = String::from(url);
        if !seen.insert(url.clone()) || !subjects.reads(&url) {
            continue;
        }
        links.push(url);
        if links.len() == MAX_LINKS {
            break;
        }
    }
    let lookups = links.iter().map(|url| async move {
        let lookup = subjects.subject(cwd, url);
        let summary = tokio::time::timeout(LOOKUP_TIMEOUT, lookup)
            .await
            .ok()
            .flatten()
            .and_then(|subject| {
                talia_json::to_string(&Summary {
                    title: head(&subject.title, MAX_LINKED_TITLE),
                    body: head(subject.body.as_deref().unwrap_or_default(), MAX_LINKED_BODY),
                })
                .ok()
            });
        match summary {
            Some(summary) => format!("{url}\n{summary}"),
            None => format!("{url}: unavailable"),
        }
    });
    let lines = futures_util::future::join_all(lookups).await;
    (!lines.is_empty()).then(|| lines.join("\n\n"))
}
