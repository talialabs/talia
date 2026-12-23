//! Links to a file or lines of a pull request's diff, as the hosts write them
//! (`shared/pullRequestAnchor.ts`). Of its digests only MD5, long retired, is not matched.

use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::review::Spot;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// The code tab, at no file.
    Code,
    File {
        digest: String,
        range: Option<Range>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub start: Spot,
    pub end: Spot,
    /// GitLab's old counter: the line it names when that old line was removed.
    pub old_line: Option<u32>,
}

/// The path, the query and the fragment of an address.
fn parts(url: &str) -> Option<(&str, &str, &str)> {
    let after = url.split_once("://")?.1;
    let (before, hash) = after.split_once('#').unwrap_or((after, ""));
    let (before, query) = before.split_once('?').unwrap_or((before, ""));
    let path = before.find('/').map_or("/", |at| &before[at..]);
    Some((path, query, hash))
}

fn value<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
}

fn number(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

fn hex(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn commit_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && hex(text)
}

/// The segments after the pull request's number.
fn under_pull(path: &str) -> Option<Vec<&str>> {
    let segments: Vec<&str> = path.split('/').collect();
    let at = (1..segments.len()).find(|&at| {
        let kind = segments[at - 1].to_ascii_lowercase();
        let named = matches!(
            kind.as_str(),
            "pull" | "pulls" | "pull-requests" | "merge_requests"
        );
        named && number(segments[at]).is_some()
    })?;
    Some(segments[at + 1..].to_vec())
}

fn code_path(path: &str) -> bool {
    let Some(rest) = under_pull(path) else {
        return false;
    };
    match rest.first().map(|one| one.to_ascii_lowercase()).as_deref() {
        Some("files" | "changes" | "diffs" | "diff") => true,
        Some("commits") => rest.get(1).is_some_and(|id| commit_id(id)),
        _ => false,
    }
}

fn line(side: &str, line: u32) -> Spot {
    if side.eq_ignore_ascii_case("l") {
        Spot::Old(line)
    } else {
        Spot::New(line)
    }
}

/// GitHub's `diff-<digest>R10-L12`.
fn github(hash: &str) -> Option<Anchor> {
    let rest = hash
        .get(..5)
        .filter(|head| head.eq_ignore_ascii_case("diff-"))
        .map(|_| &hash[5..])?;
    let length = rest.bytes().take_while(u8::is_ascii_hexdigit).count();
    let (digest, lines) = rest.split_at(length);
    if !matches!(length, 9 | 32 | 40 | 64) {
        return None;
    }
    let digest = digest.to_ascii_lowercase();
    if lines.is_empty() {
        return Some(Anchor::File {
            digest,
            range: None,
        });
    }
    let spot = |text: &str| {
        let side = text
            .get(..1)
            .filter(|side| matches!(*side, "L" | "R" | "l" | "r"))?;
        Some(line(side, number(&text[1..]).filter(|&n| n > 0)?))
    };
    let (first, second) = lines.split_once('-').unwrap_or((lines, lines));
    Some(Anchor::File {
        digest,
        range: Some(Range {
            start: spot(first)?,
            end: spot(second)?,
            old_line: None,
        }),
    })
}

/// GitLab's `<sha1>_<old>_<new>` and Rapid Diffs' `line_<prefix>_<old>` or `_A<new>`.
fn gitlab(hash: &str, file: Option<&str>) -> Option<Anchor> {
    let one = |spot: Spot, old_line: Option<u32>| {
        let n = match spot {
            Spot::Old(n) | Spot::New(n) => n,
        };
        (n > 0).then_some(Range {
            start: spot,
            end: spot,
            old_line: old_line.filter(|&n| n > 0),
        })
    };
    let lower = hash.to_ascii_lowercase();
    if let Some(rapid) = lower.strip_prefix("line_")
        && let Some((digest, at)) = rapid.split_once('_')
        && digest.len() == 9
        && hex(digest)
    {
        let added = at.strip_prefix('a');
        if let Some(n) = number(added.unwrap_or(at)) {
            let spot = if added.is_some() {
                Spot::New(n)
            } else {
                Spot::Old(n)
            };
            return Some(Anchor::File {
                digest: digest.to_owned(),
                range: one(spot, None),
            });
        }
    }
    let code = lower.strip_prefix("diff-content-").unwrap_or(&lower);
    let mut pieces = code.split('_');
    let digest = pieces.next().filter(|d| d.len() == 40 && hex(d));
    let counters = (pieces.next(), pieces.next(), pieces.next());
    let found = digest.and_then(|digest| match counters {
        (None, ..) => Some((digest.to_owned(), None)),
        (Some(old), Some(new), None) => {
            let (old, new) = (number(old)?, number(new)?);
            // A deleted file has no new side, so its new counter is 0.
            let range = if new == 0 {
                one(Spot::Old(old), None)
            } else {
                one(Spot::New(new), Some(old))
            };
            Some((digest.to_owned(), range))
        }
        _ => None,
    });
    let beside = || {
        let file = file.filter(|f| hash.is_empty() && f.len() == 40 && hex(f))?;
        Some((file.to_ascii_lowercase(), None))
    };
    found
        .or_else(beside)
        .map(|(digest, range)| Anchor::File { digest, range })
}

fn comment(hash: &str, merge_request: bool) -> bool {
    let hash = hash.to_ascii_lowercase();
    let numbered = |prefix: &str| hash.strip_prefix(prefix).and_then(number).is_some();
    let flat = hash
        .strip_prefix("discussion-diff-")
        .is_some_and(|rest| rest.bytes().next().is_some_and(|b| b.is_ascii_digit()));
    flat || (merge_request && numbered("note_"))
        || [
            "issuecomment-",
            "pullrequestreview-",
            "discussion_r",
            "r",
            "commitcomment-",
            "event-",
            "comment-",
        ]
        .iter()
        .any(|prefix| numbered(prefix))
}

/// Where in the diff a link points; none for one that points elsewhere.
#[must_use]
pub fn parse(url: &str) -> Option<Anchor> {
    let (path, query, hash) = parts(url)?;
    let fallback = || {
        let azure = path.to_ascii_lowercase().contains("/pullrequest/")
            && value(query, "_a").is_some_and(|tab| tab.eq_ignore_ascii_case("files"));
        (code_path(path) || azure).then_some(Anchor::Code)
    };
    let merge_request = path.contains("/-/merge_requests/");
    if merge_request {
        let diffs = path.trim_end_matches('/').ends_with("/diffs");
        let file = diffs.then(|| value(query, "file")).flatten();
        if let Some(found) = gitlab(hash, file) {
            return Some(found);
        }
    }
    if hash.is_empty() {
        return fallback();
    }
    if let Some(found) = github(hash) {
        return Some(found);
    }
    // A comment's link points at the conversation.
    if comment(hash, merge_request) {
        return None;
    }
    fallback()
}

/// The commit whose diff the link is of.
#[must_use]
pub fn commit(url: &str) -> Option<String> {
    let (path, query, _) = parts(url)?;
    let found =
        if path.contains("/-/merge_requests/") && path.trim_end_matches('/').ends_with("/diffs") {
            value(query, "commit_id")
        } else {
            let rest = under_pull(path)?;
            let of = rest.first().map(|one| one.to_ascii_lowercase());
            let named = matches!(of.as_deref(), Some("commits"))
                || (matches!(of.as_deref(), Some("changes")) && path.contains("/pull/"));
            let last = rest.len() == 2 || (rest.len() == 3 && rest[2].is_empty());
            rest.get(1).copied().filter(|_| named && last)
        };
    found
        .filter(|id| commit_id(id))
        .map(str::to_ascii_lowercase)
}

/// Whether the digest of a link names this file.
#[must_use]
pub fn names(digest: &str, path: &str) -> bool {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    match digest.len() {
        // GitLab's, whole or cut short.
        9 | 40 => hex(&<Sha1 as sha1::Digest>::digest(path.as_bytes())).starts_with(digest),
        64 => hex(&Sha256::digest(path.as_bytes())) == digest,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn spot(at: Spot) -> Value {
        match at {
            Spot::Old(n) => json!(["left", n]),
            Spot::New(n) => json!(["right", n]),
        }
    }

    #[test]
    fn links_are_read_as_the_web_app_reads_them() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/upstream/expected/pull_link.json"))
                .expect("the expectations");
        for case in &cases {
            let url = case[0].as_str().expect("an address");
            let read = match parse(url) {
                None => Value::Null,
                Some(Anchor::Code) => json!("code"),
                Some(Anchor::File { digest, range }) => json!([
                    digest,
                    range.map(|r| json!([spot(r.start), spot(r.end), r.old_line])),
                    names(&digest, "src/lamp.ts"),
                ]),
            };
            assert_eq!(read, case[1], "{url}");
            assert_eq!(json!(commit(url)), case[2], "{url}");
        }
        assert!(cases.len() > 100);
    }
}
