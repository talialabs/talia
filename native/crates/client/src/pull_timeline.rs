//! The Timeline tab of a pull request (`PullRequestTimelineTab`, `buildPullRequestRail`): its
//! life, each push, each time a review was asked for and each verdict.

use std::collections::BTreeMap;
use std::io;
use std::sync::LazyLock;

use regress::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::lenient;
use crate::pull_talk::Item;
use crate::store::Store;
use crate::time::{Millis, millis};

/// The whole date and time of a row, as the web app says it over the age: `12/20/2026, 3:00:00 PM`.
#[must_use]
pub fn full_date(at: &str) -> String {
    full_date_in(at, &jiff::tz::TimeZone::system(), crate::time::hour12())
}

fn full_date_in(at: &str, zone: &jiff::tz::TimeZone, hour12: bool) -> String {
    let Some(instant) = millis(at).and_then(|at| jiff::Timestamp::from_millisecond(at).ok()) else {
        return String::new();
    };
    let format = if hour12 {
        "%-m/%-d/%Y, %-I:%M:%S %p"
    } else {
        "%d/%m/%Y, %H:%M:%S"
    };
    instant
        .to_zoned_datetime(zone.clone())
        .strftime(format)
        .to_string()
}

/// Line comments are drafted before the review is submitted, so they may predate it a little.
const THREAD_WINDOW: Millis = 60_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Approved,
    ChangesRequested,
    Dismissed,
}

impl Outcome {
    /// `pullRequestReviewOutcome`: none for a review state that is no verdict.
    #[must_use]
    pub fn of(state: Option<&str>) -> Option<Self> {
        match state?.trim().to_lowercase().replace('_', "-").as_str() {
            "approved" => Some(Self::Approved),
            "changes-requested" => Some(Self::ChangesRequested),
            "dismissed" => Some(Self::Dismissed),
            _ => None,
        }
    }

    /// What stands after the name.
    #[must_use]
    pub fn verb(self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::ChangesRequested => "requested changes",
            Self::Dismissed => "had a review dismissed",
        }
    }

    /// Said of a verdict that is older than the newest commit.
    #[must_use]
    pub fn stale_words(self) -> &'static str {
        match self {
            Self::Approved => "Approved earlier changes",
            Self::ChangesRequested => "Changes requested earlier changes",
            Self::Dismissed => "Review dismissed earlier changes",
        }
    }
}

/// How a commit's own checks came out.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Checks {
    pub state: String,
    pub passed: u64,
    pub total: u64,
}

/// A thread of lines that a review opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub path: String,
    pub line: Option<u64>,
    pub resolved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Opened {
        actor: Option<String>,
    },
    Merged,
    Closed,
    Commit {
        headline: String,
        author: Option<String>,
        checks: Option<Checks>,
        /// Lines added and deleted, where the host says it.
        lines: Option<(u64, u64)>,
    },
    Requested {
        actor: Option<String>,
        reviewers: Vec<String>,
        /// Each of them had reviewed before, so this asks them to look again.
        again: bool,
    },
    Review {
        author: Option<String>,
        body: String,
        url: Option<String>,
        outcome: Outcome,
        threads: Vec<Thread>,
    },
    /// Comments that followed each other, by their place among what was said.
    Comments {
        items: Vec<usize>,
        authors: Vec<String>,
    },
    /// A conversation on lines of the code.
    Talk {
        item: usize,
    },
}

/// One row. `id` is the commit's for a commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub at: String,
    pub kind: Kind,
}

impl Entry {
    /// What tells this row from every other.
    #[must_use]
    pub fn key(&self) -> String {
        let kind = match self.kind {
            Kind::Opened { .. } => "opened",
            Kind::Merged => "merged",
            Kind::Closed => "closed",
            Kind::Commit { .. } => "commit",
            Kind::Requested { .. } => "review-request",
            Kind::Review { .. } => "review",
            Kind::Comments { .. } => "comments",
            Kind::Talk { .. } => "thread",
        };
        format!("{kind}:{}", self.id)
    }
}

/// What the rail takes from `pullRequests.detail`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Life<'a> {
    pub created_at: &'a str,
    pub author: Option<&'a str>,
    pub merged_at: Option<&'a str>,
    pub closed_at: Option<&'a str>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Actor {
    login: String,
}

fn login(actor: Option<Actor>) -> Option<String> {
    actor.map(|actor| actor.login)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Comment {
    id: String,
    author: Option<Actor>,
    body: String,
    created_at: String,
    url: Option<String>,
    review_state: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ReviewThread {
    path: String,
    line: Option<u64>,
    is_resolved: bool,
    #[serde(deserialize_with = "lenient::rows")]
    comments: Vec<Comment>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Commit {
    oid: String,
    message_headline: String,
    committed_date: String,
    #[serde(deserialize_with = "lenient::rows")]
    authors: Vec<Actor>,
    checks: Option<Checks>,
    additions: Option<u64>,
    deletions: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Request {
    actor: Option<Actor>,
    reviewer: Actor,
    created_at: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Activity {
    #[serde(deserialize_with = "lenient::rows")]
    comments: Vec<Comment>,
    #[serde(deserialize_with = "lenient::rows")]
    review_threads: Vec<ReviewThread>,
    #[serde(deserialize_with = "lenient::rows")]
    commits: Vec<Commit>,
    #[serde(deserialize_with = "lenient::rows")]
    review_requests: Vec<Request>,
}

fn at(text: &str) -> Millis {
    millis(text).unwrap_or(0)
}

fn lower(login: Option<&str>) -> Option<String> {
    login.map(str::to_lowercase)
}

struct Verdict {
    id: String,
    author: Option<String>,
    body: String,
    url: Option<String>,
    at: String,
    outcome: Outcome,
}

/// `buildPullRequestRail`: the newest first. What was said comes in with [`with_talk`].
#[must_use]
pub fn rail(life: &Life<'_>, activity: &Value) -> Vec<Entry> {
    let activity = Activity::deserialize(activity).unwrap_or_default();
    let mut verdicts: Vec<Verdict> = activity
        .comments
        .into_iter()
        .filter_map(|comment| {
            Some(Verdict {
                outcome: Outcome::of(comment.review_state.as_deref())?,
                id: comment.id,
                author: login(comment.author),
                body: comment.body,
                url: comment.url,
                at: comment.created_at,
            })
        })
        .collect();
    verdicts.sort_by_key(|verdict| at(&verdict.at));

    let mut events = vec![Entry {
        id: "created".to_owned(),
        at: life.created_at.to_owned(),
        kind: Kind::Opened {
            actor: life.author.map(str::to_owned),
        },
    }];
    events.extend(activity.commits.into_iter().map(|commit| Entry {
        id: commit.oid,
        at: commit.committed_date,
        kind: Kind::Commit {
            headline: commit.message_headline,
            author: commit.authors.into_iter().next().map(|actor| actor.login),
            checks: commit.checks,
            lines: commit.additions.zip(commit.deletions),
        },
    }));

    // One row for one press: asking several at once lands as several events that share who
    // asked and when.
    let mut requests: Vec<Entry> = Vec::new();
    for event in activity.review_requests {
        let actor = login(event.actor);
        let reviewer = event.reviewer.login;
        let before = verdicts.iter().any(|verdict| {
            lower(verdict.author.as_deref()) == Some(reviewer.to_lowercase())
                && at(&verdict.at) < at(&event.created_at)
        });
        if let Some(Entry {
            at: last_at,
            kind:
                Kind::Requested {
                    actor: last_actor,
                    reviewers,
                    again,
                },
            ..
        }) = requests.last_mut()
            && lower(last_actor.as_deref()) == lower(actor.as_deref())
            && (at(last_at) - at(&event.created_at)).abs() < 5_000
        {
            reviewers.push(reviewer);
            *again = *again && before;
            continue;
        }
        requests.push(Entry {
            id: format!("request:{}:{reviewer}", event.created_at),
            at: event.created_at,
            kind: Kind::Requested {
                actor,
                reviewers: vec![reviewer],
                again: before,
            },
        });
    }
    events.append(&mut requests);

    let mut reviews = Vec::new();
    for (index, verdict) in verdicts.iter().enumerate() {
        let who = lower(verdict.author.as_deref());
        let from = verdicts[..index]
            .iter()
            .rfind(|one| lower(one.author.as_deref()) == who)
            .map_or(Millis::MIN, |one| at(&one.at) + THREAD_WINDOW);
        let to = at(&verdict.at) + THREAD_WINDOW;
        let threads = activity
            .review_threads
            .iter()
            .filter(|thread| {
                thread.comments.first().is_some_and(|first| {
                    let author = first.author.as_ref().map(|one| one.login.to_lowercase());
                    let when = at(&first.created_at);
                    who.is_some() && author == who && when > from && when <= to
                })
            })
            .map(|thread| Thread {
                path: thread.path.clone(),
                line: thread.line,
                resolved: thread.is_resolved,
            })
            .collect();
        reviews.push(Entry {
            id: verdict.id.clone(),
            at: verdict.at.clone(),
            kind: Kind::Review {
                author: verdict.author.clone(),
                body: verdict.body.clone(),
                url: verdict.url.clone(),
                outcome: verdict.outcome,
                threads,
            },
        });
    }
    events.append(&mut reviews);

    let ended = |id: &str, at: &str, kind| Entry {
        id: id.to_owned(),
        at: at.to_owned(),
        kind,
    };
    if let Some(when) = life.merged_at.filter(|when| !when.is_empty()) {
        events.push(ended("merged", when, Kind::Merged));
    } else if let Some(when) = life.closed_at.filter(|when| !when.is_empty()) {
        events.push(ended("closed", when, Kind::Closed));
    }
    // `orderByTime`: ties keep their order, and newest first reverses it.
    events.sort_by_key(|event| at(&event.at));
    events.reverse();
    events
}

/// The rail with what was said between its rows, in the order they are shown: comments that follow
/// each other are one row, a conversation on the code is its own
/// (`groupPullRequestTimelineConversations`). A verdict is in the rail already.
#[must_use]
pub fn with_talk(mut rail: Vec<Entry>, items: &[Item], oldest_first: bool) -> Vec<Entry> {
    let said = items.iter().enumerate().filter_map(|(index, item)| {
        let or_place = |id: &str| {
            if id.is_empty() {
                index.to_string()
            } else {
                id.to_owned()
            }
        };
        match item {
            Item::Comment(one) if Outcome::of(one.review.as_deref()).is_some() => None,
            Item::Comment(one) => Some(Entry {
                id: or_place(&one.id),
                at: one.at.clone(),
                kind: Kind::Comments {
                    items: vec![index],
                    authors: vec![one.author.clone()],
                },
            }),
            Item::Thread(thread) => Some(Entry {
                id: or_place(&thread.id),
                at: thread.comments.first()?.at.clone(),
                kind: Kind::Talk { item: index },
            }),
        }
    });
    rail.extend(said);
    rail.sort_by_key(|entry| std::cmp::Reverse(at(&entry.at)));
    if oldest_first {
        rail.reverse();
    }
    let mut rows: Vec<Entry> = Vec::new();
    for entry in rail {
        if let Kind::Comments { items, authors } = &entry.kind
            && let Some(Entry {
                id,
                at,
                kind:
                    Kind::Comments {
                        items: held,
                        authors: known,
                    },
            }) = rows.last_mut()
        {
            held.extend(items);
            known.extend(
                authors
                    .iter()
                    .filter(|one| !known.contains(one))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
            // A new comment joins at the newest end: by its oldest the row stays the same one.
            // Its time is that of the newest, so that it counts as new with it.
            if oldest_first {
                *at = entry.at;
            } else {
                *id = entry.id;
            }
            continue;
        }
        rows.push(entry);
    }
    rows
}

/// When the newest commit of the rail was made.
#[must_use]
pub fn newest_commit(entries: &[Entry]) -> Option<Millis> {
    entries
        .iter()
        .filter(|entry| matches!(entry.kind, Kind::Commit { .. }))
        .filter_map(|entry| millis(&entry.at))
        .max()
}

/// Whether a verdict was given before the newest commit.
#[must_use]
pub fn stale(verdict_at: &str, newest_commit: Option<Millis>) -> bool {
    matches!((millis(verdict_at), newest_commit), (Some(verdict), Some(commit)) if verdict < commit)
}

/// Before which of the rows, in the order they are shown, the line "New since you looked" goes.
/// Only with rows on both sides of it.
#[must_use]
pub fn divider(shown: &[Entry], newest_first: bool, seen: Option<Millis>) -> Option<usize> {
    let seen = seen?;
    let new = |entry: &Entry| millis(&entry.at).is_some_and(|at| at > seen);
    if !shown.iter().any(new) || shown.iter().all(new) {
        return None;
    }
    shown.iter().position(|entry| new(entry) != newest_first)
}

static COMMENTS: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"<!--[\s\S]*?-->", "u"));

fn pattern(source: &str, flags: &str) -> Option<Regex> {
    Regex::with_flags(source, flags).ok()
}

/// `visibleBody`: none where there are only hidden comments.
#[must_use]
pub fn visible_body(body: &str) -> Option<String> {
    let left = match COMMENTS.as_ref() {
        Some(comments) => comments.replace_all(body, ""),
        None => body.to_owned(),
    };
    if trim(&left).is_empty() {
        return None;
    }
    // `replace(/^\s*\n/, "").trimEnd()`: the blank lines before the first words go.
    let blank = body.len() - body.trim_start_matches(space).len();
    let from = body[..blank].rfind('\n').map_or(0, |at| at + 1);
    Some(body[from..].trim_end_matches(space).to_owned())
}

/// What JavaScript's `\s` and `trim` take as blank.
fn space(one: char) -> bool {
    (one.is_whitespace() && one != '\u{85}') || one == '\u{feff}'
}

fn trim(text: &str) -> &str {
    text.trim_matches(space)
}

/// `pullRequestBodyPreview`: the body as one plain line, under a row that is closed.
#[must_use]
pub fn preview(body: &str) -> String {
    static PASSES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"<!--[\s\S]*?-->", "u", ""),
            (r"<details\b[^>]*>[\s\S]*?<\/details>", "iu", " "),
            (r"<\/?[a-z][^>]*>", "iu", " "),
            (r"^\s*>?\s*\[!\w+\]\s*$", "mu", ""),
            (r"!?(\[([^\]]+)\])\([^)]*\)", "u", "$2"),
            (r"^[\s>#*-]+", "mu", ""),
            (r"[*`]", "u", ""),
            (r"\s+", "u", " "),
        ]
        .into_iter()
        .filter_map(|(source, flags, with)| Some((pattern(source, flags)?, with)))
        .collect()
    });
    let text = PASSES.iter().fold(body.to_owned(), |text, (pass, with)| {
        pass.replace_all(&text, with)
    });
    trim(&text).to_owned()
}

const SEEN: &str = "pull-timeline-seen.json";
const KEPT: usize = 500;

impl Store {
    fn timelines_seen(&self) -> BTreeMap<String, Millis> {
        let kept = std::fs::read_to_string(self.folder().join(SEEN)).unwrap_or_default();
        serde_json::from_str(&kept).unwrap_or_default()
    }

    /// When this device last showed the timeline of the pull request at this address.
    #[must_use]
    pub fn timeline_seen(&self, url: &str) -> Option<Millis> {
        self.timelines_seen().get(url).copied()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_timeline_seen(&self, url: &str, now: Millis) -> io::Result<()> {
        let _held = self.hold_choices()?;
        let mut seen = self.timelines_seen();
        seen.insert(url.to_owned(), now);
        while seen.len() > KEPT {
            let oldest = seen.iter().min_by_key(|(_, at)| **at);
            let Some(oldest) = oldest.map(|(url, _)| url.clone()) else {
                break;
            };
            seen.remove(&oldest);
        }
        self.put_file(SEEN, serde_json::to_string(&seen)?.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn expected() -> Value {
        serde_json::from_str(include_str!(
            "../tests/upstream/expected/pull_timeline.json"
        ))
        .expect("the expectations")
    }

    fn said(entry: &Entry) -> Value {
        let mut said = json!({"key": entry.key(), "at": entry.at});
        match &entry.kind {
            Kind::Opened { actor } => said["actor"] = json!(actor),
            Kind::Requested {
                actor,
                reviewers,
                again,
            } => {
                said["actor"] = json!(actor);
                said["reviewers"] = json!(reviewers);
                said["again"] = json!(again);
            }
            Kind::Review {
                outcome, threads, ..
            } => {
                said["outcome"] = json!(match outcome {
                    Outcome::Approved => "approved",
                    Outcome::ChangesRequested => "changes-requested",
                    Outcome::Dismissed => "dismissed",
                });
                let paths: Vec<_> = threads.iter().map(|thread| &thread.path).collect();
                said["threads"] = json!(paths);
            }
            _ => {}
        }
        said
    }

    #[test]
    fn the_rail_is_the_web_apps() {
        let expected = expected();
        for case in expected["rails"].as_array().expect("rails") {
            let detail = &case["detail"];
            let life = Life {
                created_at: detail["createdAt"].as_str().unwrap_or_default(),
                author: detail["author"]["login"].as_str(),
                merged_at: detail["mergedAt"].as_str(),
                closed_at: detail["closedAt"].as_str(),
            };
            let entries = rail(&life, detail);
            let found: Vec<Value> = entries.iter().map(said).collect();
            assert_eq!(Value::from(found), case["rail"], "{detail}");
            let newest = newest_commit(&entries);
            for entry in &entries {
                if let Kind::Review { .. } = entry.kind {
                    let wanted = case["stale"][&entry.id].as_bool();
                    assert_eq!(Some(stale(&entry.at, newest)), wanted, "{detail}");
                }
            }
        }
    }

    #[test]
    fn what_was_said_stands_between_the_rows_and_comments_in_a_row_are_one() {
        let said = |id: &str, by: &str, at: &str| {
            json!({"id": id, "kind": "issue-comment", "author": {"login": by}, "body": "So.",
                "createdAt": at})
        };
        let mut verdict = said("v", "bea", "2026-01-04T00:00:00Z");
        verdict["reviewState"] = "APPROVED".into();
        let activity = json!({
            "comments": [
                said("a", "bea", "2026-01-02T01:00:00Z"),
                said("b", "cal", "2026-01-02T02:00:00Z"),
                said("c", "cal", "2026-01-03T02:00:00Z"),
                verdict,
            ],
            "reviewThreads": [{"id": "t", "path": "src/lamp.ts", "line": 4, "comments": [
                said("d", "bea", "2026-01-02T03:00:00Z")]}],
            "commits": [{"oid": "1", "messageHeadline": "Lamp", "additions": 4, "deletions": 1,
                "committedDate": "2026-01-03T00:00:00Z"}],
        });
        let life = Life {
            created_at: "2026-01-01T00:00:00Z",
            ..Life::default()
        };
        let items = crate::pull_talk::read(&activity).items;
        let keys = |oldest_first| {
            let rows = with_talk(rail(&life, &activity), &items, oldest_first);
            rows.iter().map(Entry::key).collect::<Vec<_>>()
        };
        let mut wanted = [
            "review:v",
            "comments:c",
            "commit:1",
            "thread:t",
            "comments:a",
            "opened:created",
        ];
        assert_eq!(keys(false), wanted);
        wanted.reverse();
        assert_eq!(keys(true), wanted);
        let turned = with_talk(rail(&life, &activity), &items, true);
        assert_eq!(turned[1].at, "2026-01-02T02:00:00Z");
        let rows = with_talk(rail(&life, &activity), &items, false);
        assert_eq!(rows[4].at, "2026-01-02T02:00:00Z");
        let Kind::Comments { items, authors } = &rows[4].kind else {
            panic!("comments");
        };
        assert_eq!(
            (items.len(), &authors[..]),
            (2, &["cal".to_owned(), "bea".to_owned()][..])
        );
        let Kind::Commit { lines, .. } = &rows[2].kind else {
            panic!("a commit");
        };
        assert_eq!(*lines, Some((4, 1)));
    }

    #[test]
    fn a_body_reads_as_the_web_app_reads_it() {
        for case in expected()["bodies"].as_array().expect("bodies") {
            let body = case["body"].as_str().expect("a body");
            assert_eq!(preview(body), case["preview"], "{body:?}");
            assert_eq!(
                visible_body(body).as_deref(),
                case["visible"].as_str(),
                "{body:?}"
            );
        }
    }

    #[test]
    fn the_line_of_what_is_new_stands_between_old_and_new() {
        let entry = |at: &str| Entry {
            id: at.to_owned(),
            at: at.to_owned(),
            kind: Kind::Merged,
        };
        let newest = [entry("2026-01-03T00:00:00Z"), entry("2026-01-01T00:00:00Z")];
        let seen = millis("2026-01-02T00:00:00Z");
        assert_eq!(divider(&newest, true, seen), Some(1));
        let oldest = [newest[1].clone(), newest[0].clone()];
        assert_eq!(divider(&oldest, false, seen), Some(1));
        assert_eq!(divider(&newest, true, Some(0)), None);
        assert_eq!(divider(&newest, true, millis("2027-01-01T00:00:00Z")), None);
        assert_eq!(divider(&newest, true, None), None);
    }
}

#[cfg(test)]
mod full_date_tests {
    use super::*;

    #[test]
    fn a_row_says_its_whole_date() {
        let zone = jiff::tz::TimeZone::UTC;
        let at = "2026-12-03T15:04:05.000Z";
        assert_eq!(full_date_in(at, &zone, true), "12/3/2026, 3:04:05 PM");
        assert_eq!(full_date_in(at, &zone, false), "03/12/2026, 15:04:05");
        assert_eq!(full_date_in("soon", &zone, true), "");
    }
}
