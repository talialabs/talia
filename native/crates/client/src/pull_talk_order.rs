//! In which order a pull request's conversation is read (`PullRequestSummaryTab` and
//! `pullRequestDetail.logic`): requests for changes that still stand are pinned on top, threads
//! still open on a line lead, the ten newest of the rest follow, and what needs nobody (resolved,
//! dismissed and bot talk) is folded at the end. Also the link a person follows to one comment
//! (`shared/pullRequestAnchor`).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Store;
use crate::pull_talk::{Item, Remark, Talk, Thread};
use crate::time::{Millis, millis};
use crate::unsent::write_private;

/// Conversations shown at first, and how many "Show more" adds.
pub const PAGE: usize = 10;
/// The same inside the folded end.
pub const FOLD_PAGE: usize = 20;

/// Which talk is shown besides people's open one. Both are off until chosen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filter {
    pub bots: bool,
    pub resolved: bool,
}

const FILTER: &str = "pull-comment-filter.json";

impl Store {
    /// The filter as it was last left, for every pull request.
    #[must_use]
    pub fn pull_comment_filter(&self) -> Filter {
        std::fs::read_to_string(self.folder().join(FILTER))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_pull_comment_filter(&self, filter: Filter) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(&filter).map_err(std::io::Error::other)?;
        write_private(self.folder(), FILTER, &bytes)
    }
}

/// What the order needs that a comment does not show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// Comments a bot wrote, by id.
    bots: BTreeSet<String>,
    /// Comments whose author the host no longer knows.
    ghosts: BTreeSet<String>,
    /// The review that posted a comment on a line, by the comment's id.
    reviews: BTreeMap<String, String>,
    newest_commit: Option<Millis>,
    /// Who was asked for a review and when, oldest first.
    requests: Vec<(String, String)>,
    /// The host has more comments than were read.
    pub truncated: bool,
}

/// Of an answer of `pullRequests.activity`.
#[must_use]
pub fn facts(activity: &Value) -> Facts {
    let mut facts = Facts {
        truncated: activity["commentsTruncated"] == Value::Bool(true),
        ..Facts::default()
    };
    let rows = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let mut note = |comment: &Value| {
        let Some(id) = comment["id"].as_str() else {
            return;
        };
        if comment["author"]["isBot"] == Value::Bool(true) {
            facts.bots.insert(id.to_owned());
        }
        if comment["author"]["login"].as_str().is_none() {
            facts.ghosts.insert(id.to_owned());
        }
        if let Some(url) = comment["reviewUrl"].as_str() {
            facts.reviews.insert(id.to_owned(), url.to_owned());
        }
    };
    for comment in rows(&activity["comments"]) {
        note(&comment);
    }
    for threads in ["reviewThreads", "overviewThreads"] {
        for thread in rows(&activity[threads]) {
            for comment in rows(&thread["comments"]) {
                note(&comment);
            }
        }
    }
    facts.newest_commit = rows(&activity["commits"])
        .iter()
        .filter_map(|commit| millis(commit["committedDate"].as_str()?))
        .max();
    facts.requests = rows(&activity["reviewRequests"])
        .iter()
        .filter_map(|one| {
            let login = one["reviewer"]["login"].as_str()?.to_lowercase();
            Some((login, one["createdAt"].as_str()?.to_owned()))
        })
        .collect();
    facts
}

/// `pullRequestReviewOutcome`.
fn outcome(state: Option<&str>) -> Option<&'static str> {
    match state?.trim().to_lowercase().replace('_', "-").as_str() {
        "approved" => Some("approved"),
        "changes-requested" => Some("changes-requested"),
        "dismissed" => Some("dismissed"),
        _ => None,
    }
}

/// The comments of one conversation.
#[must_use]
pub fn comments(item: &Item) -> &[Remark] {
    match item {
        Item::Comment(one) => std::slice::from_ref(one),
        Item::Thread(thread) => &thread.comments,
    }
}

/// What a conversation is known by.
#[must_use]
pub fn id(item: &Item) -> &str {
    match item {
        Item::Comment(one) => &one.id,
        Item::Thread(thread) => &thread.id,
    }
}

/// Resolved, or a review that was dismissed.
fn finished(one: &Remark, thread: Option<&Thread>) -> bool {
    thread.is_some_and(|thread| thread.resolved)
        || outcome(one.review.as_deref()) == Some("dismissed")
}

impl Facts {
    fn bot(&self, one: &Remark) -> bool {
        self.bots.contains(&one.id)
    }

    /// Outdated, open, and only bots ever spoke in it.
    fn outdated_bot_only(&self, thread: &Thread) -> bool {
        thread.outdated && !thread.resolved && thread.comments.iter().all(|one| self.bot(one))
    }

    /// Whether this conversation is folded with the finished ones where it is a thread.
    #[must_use]
    pub fn folds(&self, thread: &Thread) -> bool {
        thread
            .comments
            .first()
            .is_some_and(|root| finished(root, Some(thread)))
            || self.outdated_bot_only(thread)
    }

    fn passes(&self, item: &Item, filter: Filter) -> bool {
        let thread = match item {
            Item::Thread(thread) => Some(thread),
            Item::Comment(_) => None,
        };
        // One member that passes keeps a finding beside a person's answer to a bot.
        comments(item).iter().any(|one| {
            let verdict = matches!(
                outcome(one.review.as_deref()),
                Some("approved" | "changes-requested")
            );
            (filter.bots || !self.bot(one) || verdict)
                && (filter.resolved || !finished(one, thread))
        })
    }

    /// `isPullRequestConversationItemQuiet`.
    fn quiet(&self, item: &Item, open_reviews: &BTreeSet<&str>) -> bool {
        match item {
            Item::Thread(thread) => self.folds(thread),
            Item::Comment(one) => {
                let outcome = outcome(one.review.as_deref());
                if outcome == Some("dismissed") {
                    return true;
                }
                if !self.bot(one) {
                    return false;
                }
                let has_open = one.kind == "review"
                    && outcome != Some("approved")
                    && one
                        .url
                        .as_deref()
                        .is_some_and(|url| open_reviews.contains(url));
                !has_open
            }
        }
    }
}

/// A request for changes that still stands (`pullRequestConversationSummary`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pinned {
    /// Which of `talk.items`.
    pub item: usize,
    /// Open threads of the same reviewer, read below it.
    pub below: usize,
    /// When the reviewer was asked again after the verdict.
    pub asked_again: Option<String>,
}

fn standing(talk: &Talk) -> Vec<Pinned> {
    let facts = &talk.facts;
    // By login, in the order each was first heard.
    let mut latest: Vec<(String, &'static str, usize)> = Vec::new();
    for (index, item) in talk.items.iter().enumerate() {
        let Item::Comment(one) = item else { continue };
        let Some(outcome) = outcome(one.review.as_deref()) else {
            continue;
        };
        let key = if facts.ghosts.contains(&one.id) {
            format!("ghost:{}", one.id)
        } else {
            one.author.clone()
        };
        match latest.iter_mut().find(|(login, ..)| *login == key) {
            // Hosts can return reviews out of order.
            Some(held) => {
                let at = |index: usize| comments(&talk.items[index]).first().map(|one| &one.at);
                let newer = at(held.2).and_then(|at| millis(at)) <= millis(&one.at);
                if newer {
                    *held = (key, outcome, index);
                }
            }
            None => latest.push((key, outcome, index)),
        }
    }
    let open = open_review_threads(talk);
    latest
        .into_iter()
        .filter_map(|(key, outcome, index)| {
            let Item::Comment(one) = &talk.items[index] else {
                return None;
            };
            let at = millis(&one.at);
            let stale = matches!((at, facts.newest_commit), (Some(at), Some(last)) if at < last);
            if outcome != "changes-requested" || stale {
                return None;
            }
            let login = (!facts.ghosts.contains(&one.id)).then(|| key.to_lowercase());
            let asked_again = login.as_ref().and_then(|login| {
                facts
                    .requests
                    .iter()
                    .rev()
                    .find(|(asked, when)| asked == login && millis(when) > at)
                    .map(|(_, when)| when.clone())
            });
            let below = login.as_ref().map_or(0, |login| {
                open.iter()
                    .filter(|&&index| {
                        let first = comments(&talk.items[index]).first();
                        first.is_some_and(|one| {
                            !facts.ghosts.contains(&one.id) && one.author.to_lowercase() == *login
                        })
                    })
                    .count()
            });
            Some(Pinned {
                item: index,
                below,
                asked_again,
            })
        })
        .collect()
}

/// Unresolved threads on lines, oldest first. A thread on the request as a whole has no path.
fn open_review_threads(talk: &Talk) -> Vec<usize> {
    let open =
        |item: &Item| matches!(item, Item::Thread(one) if !one.resolved && one.path.is_some());
    { talk.items.iter().enumerate() }
        .filter_map(|(index, item)| open(item).then_some(index))
        .collect()
}

/// The folded end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fold {
    /// "2 resolved threads" and the like.
    pub label: String,
    /// Who spoke in it.
    pub authors: Vec<String>,
    /// Of `talk.items`, in the order shown.
    pub shown: Vec<usize>,
    pub hidden: usize,
}

impl Fold {
    /// The authors as the row names them.
    #[must_use]
    pub fn spoke(&self) -> String {
        if self.authors.len() <= 3 {
            self.authors.join(", ")
        } else {
            format!(
                "{} +{}",
                self.authors[..2].join(", "),
                self.authors.len() - 2
            )
        }
    }
}

fn counted(count: usize, one: &str, more: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { more })
}

fn fold(talk: &Talk, ordered: &[usize], visible: usize) -> Option<Fold> {
    if ordered.is_empty() {
        return None;
    }
    let (mut resolved, mut dismissed, mut automatic) = (false, false, false);
    let mut authors: Vec<String> = Vec::new();
    for &index in ordered {
        let item = &talk.items[index];
        let root = comments(item).first();
        match item {
            Item::Thread(_) => resolved = true,
            Item::Comment(one) => {
                if outcome(one.review.as_deref()) == Some("dismissed") {
                    dismissed = true;
                } else if talk.facts.bot(one) {
                    automatic = true;
                }
            }
        }
        if let Some(root) = root.filter(|root| !talk.facts.ghosts.contains(&root.id))
            && !authors.contains(&root.author)
        {
            authors.push(root.author.clone());
        }
    }
    let count = ordered.len();
    let label = if automatic && (resolved || dismissed) {
        format!("{count} resolved or automatic")
    } else if automatic {
        format!("{count} automatic")
    } else if resolved && dismissed {
        format!("{count} resolved or dismissed")
    } else if dismissed {
        counted(count, "dismissed review", "dismissed reviews")
    } else {
        counted(count, "resolved thread", "resolved threads")
    };
    let shown = ordered[..visible.min(count)].to_vec();
    Some(Fold {
        label,
        authors,
        hidden: count - shown.len(),
        shown,
    })
}

/// What the person has chosen.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    pub filter: Filter,
    pub newest_first: bool,
    /// Conversations asked to be shown.
    pub shown: usize,
    /// The same of the folded end.
    pub folded: usize,
    /// The anchor of the comment a followed link points at, resolved by [`resolve_anchor`].
    pub linked: Option<&'a str>,
    /// Comments whose field is open: theirs is not paged or filtered away.
    pub held: &'a [String],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Arranged {
    pub pinned: Vec<Pinned>,
    /// Open threads on lines, oldest first.
    pub open: Vec<usize>,
    /// The other conversations, in the order shown.
    pub recent: Vec<usize>,
    /// How many "Show more" would add.
    pub hidden: usize,
    pub fold: Option<Fold>,
    /// The number beside the heading.
    pub primary: usize,
    pub unresolved: usize,
    /// Comments read.
    pub loaded: usize,
    pub filtered_out: usize,
    /// Every comment is hidden by the filter.
    pub nothing_left: bool,
}

/// What is shown, and in which order.
#[must_use]
pub fn arrange(talk: &Talk, asked: &Asked) -> Arranged {
    let facts = &talk.facts;
    let count = |index: usize| comments(&talk.items[index]).len();
    let matches = |index: usize| {
        asked.linked.is_some_and(|anchor| {
            comments(&talk.items[index])
                .iter()
                .any(|one| anchor_matches(anchor, one.url.as_deref()))
        })
    };
    let held = |index: usize| {
        comments(&talk.items[index])
            .iter()
            .any(|one| asked.held.contains(&one.id))
    };
    let loaded = (0..talk.items.len()).map(count).sum();
    let filtered: Vec<usize> = (0..talk.items.len())
        .filter(|&index| {
            facts.passes(&talk.items[index], asked.filter) || matches(index) || held(index)
        })
        .collect();
    let filtered_out = loaded - filtered.iter().map(|&index| count(index)).sum::<usize>();
    let pinned = standing(talk);
    let open: Vec<usize> = open_review_threads(talk)
        .into_iter()
        .filter(|index| {
            let Item::Thread(thread) = &talk.items[*index] else {
                return false;
            };
            filtered.contains(index) && !thread.comments.is_empty() && !facts.folds(thread)
        })
        .collect();
    let open_reviews: BTreeSet<&str> = open
        .iter()
        .flat_map(|&index| comments(&talk.items[index]))
        .filter_map(|one| facts.reviews.get(&one.id).map(String::as_str))
        .collect();
    let talk_items = filtered.iter().copied().filter(|index| {
        match &talk.items[*index] {
            Item::Thread(_) => !open.contains(index),
            // What is pinned is not said twice.
            Item::Comment(_) => !pinned.iter().any(|one| one.item == *index),
        }
    });
    let (quiet, primary): (Vec<usize>, Vec<usize>) =
        talk_items.partition(|&index| facts.quiet(&talk.items[index], &open_reviews));
    let primary_count = pinned.len() + open.len() + primary.len();

    let mut visible_open: Vec<usize> = open.iter().copied().take(asked.shown).collect();
    let paged_open = visible_open.len();
    let linked_open = open.iter().copied().find(|&index| matches(index));
    for &index in &open {
        if (Some(index) == linked_open || held(index)) && !visible_open.contains(&index) {
            visible_open.push(index);
        }
    }

    let start = primary
        .len()
        .saturating_sub(asked.shown.saturating_sub(paged_open));
    let window = &primary[start..];
    let linked_talk = primary.iter().copied().find(|&index| matches(index));
    let extra = linked_talk.filter(|index| !window.contains(index));
    // One held for its open field stays where it was said.
    let mut recent: Vec<usize> = primary
        .iter()
        .copied()
        .enumerate()
        .filter(|&(at, index)| at >= start || (held(index) && Some(index) != extra))
        .map(|(_, index)| index)
        .collect();
    recent.extend(extra);
    let hidden = (open.len() - visible_open.len()) + (primary.len() - recent.len());
    let mut quiet_ordered = quiet;
    if asked.newest_first {
        recent.reverse();
        quiet_ordered.reverse();
    }
    let linked_quiet = quiet_ordered.iter().position(|&index| matches(index));
    let visible_quiet = match linked_quiet {
        Some(at) if at >= asked.folded => at + 1,
        _ => asked.folded,
    };
    Arranged {
        unresolved: open.len(),
        open: visible_open,
        recent,
        hidden,
        fold: fold(talk, &quiet_ordered, visible_quiet),
        primary: primary_count,
        pinned,
        loaded,
        filtered_out,
        nothing_left: filtered.is_empty() && filtered_out > 0,
    }
}

/// What "Show more" says.
#[must_use]
pub fn more_words(hidden: usize) -> String {
    if hidden == 1 {
        "Show 1 more conversation".to_owned()
    } else if hidden <= PAGE {
        format!("Show {hidden} more conversations")
    } else {
        format!("Show {PAGE} of {hidden} more conversations")
    }
}

#[must_use]
pub fn more_folded_words(hidden: usize) -> String {
    if hidden <= FOLD_PAGE {
        format!("Show {hidden} more")
    } else {
        format!("Show {FOLD_PAGE} of {hidden} more")
    }
}

/// The words of the host's partial read.
#[must_use]
pub fn partial_words(loaded: usize) -> String {
    let comments = counted(loaded, "comment is", "comments are");
    format!(
        "This conversation is only partially loaded. {comments} loaded; open it on the host to \
         read the rest."
    )
}

#[must_use]
pub fn nothing_left_words(filtered_out: usize) -> String {
    if filtered_out == 1 {
        "The only comment is hidden by the filter.".to_owned()
    } else {
        format!("All {filtered_out} comments are hidden by the filter.")
    }
}

/// The fragment of an address, percent escapes undone.
fn hash_of(url: &str) -> String {
    let Some((_, hash)) = url.split_once('#') else {
        return String::new();
    };
    let bytes = hash.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| hash.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// `L12`, `R3-L9`: what GitHub adds to a comment's anchor for its lines.
fn line_suffix(text: &str) -> bool {
    let one = |text: &str| -> Option<usize> {
        let rest = text.strip_prefix(['l', 'r'])?;
        let count = digits(rest);
        (count > 0).then_some(1 + count)
    };
    if text.is_empty() {
        return true;
    }
    let Some(first) = one(text) else {
        return false;
    };
    match text[first..].strip_prefix('-') {
        Some(rest) => one(rest) == Some(rest.len()),
        None => first == text.len(),
    }
}

/// `normalizePullRequestCommentAnchor`.
fn normalized(anchor: &str) -> String {
    let lower = anchor.to_lowercase();
    let rest = lower
        .strip_prefix("discussion-diff-")
        .or_else(|| lower.strip_prefix('r'));
    if let Some(rest) = rest {
        let count = digits(rest);
        if count > 0 && line_suffix(&rest[count..]) {
            return format!("discussion_r{}", &rest[..count]);
        }
    }
    lower
}

/// The comment a link names (the `timeline` anchors of `parsePullRequestAnchor`); none for a
/// link that points elsewhere.
#[must_use]
pub fn comment_anchor(url: &str) -> Option<String> {
    let after = url.split_once("://")?.1;
    let merge_request = after
        .split(['?', '#'])
        .next()
        .is_some_and(|path| path.contains("/-/merge_requests/"));
    let hash = hash_of(url).to_lowercase();
    let numbered = |prefix: &str| {
        hash.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && digits(rest) == rest.len())
    };
    let flat = hash.strip_prefix("discussion-diff-").is_some_and(|rest| {
        let count = digits(rest);
        count > 0 && line_suffix(&rest[count..])
    });
    let named = flat
        || (merge_request && numbered("note_"))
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
        .any(|prefix| numbered(prefix));
    named.then(|| normalized(&hash))
}

/// Whether this address names the anchor.
#[must_use]
pub fn anchor_matches(anchor: &str, url: Option<&str>) -> bool {
    let hash = url.map(hash_of).unwrap_or_default();
    normalized(&hash) == normalized(anchor)
}

/// A review with no words of its own is read only through the comments it posted on lines: its
/// link goes to the earliest of those (`resolvePullRequestReviewAnchor`).
#[must_use]
pub fn resolve_anchor(talk: &Talk, anchor: &str) -> String {
    let kept = anchor.to_owned();
    let review = anchor
        .to_lowercase()
        .strip_prefix("pullrequestreview-")
        .is_some_and(|rest| !rest.is_empty() && digits(rest) == rest.len());
    if !review {
        return kept;
    }
    // Loose comments, as the host's flat list has them.
    let said = talk.items.iter().filter_map(|item| match item {
        Item::Comment(one) => Some(one),
        Item::Thread(_) => None,
    });
    if { said.into_iter() }.any(|one| anchor_matches(anchor, one.url.as_deref())) {
        return kept;
    }
    let posted = { talk.items.iter() }
        .filter_map(|item| match item {
            Item::Thread(thread) => Some(&thread.comments),
            Item::Comment(_) => None,
        })
        .flatten()
        .filter(|one| {
            one.url.is_some()
                && anchor_matches(anchor, talk.facts.reviews.get(&one.id).map(String::as_str))
        })
        .min_by(|one, other| one.at.cmp(&other.at));
    let own = posted
        .and_then(|one| one.url.as_deref())
        .map(|url| normalized(&hash_of(url)))
        .unwrap_or_default();
    if own.is_empty() { kept } else { own }
}

/// Whether any comment read is the one a link names.
#[must_use]
pub fn has_anchor(talk: &Talk, anchor: &str) -> bool {
    { talk.items.iter() }
        .flat_map(comments)
        .any(|one| anchor_matches(anchor, one.url.as_deref()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::pull_talk::read;

    fn expected() -> Value {
        serde_json::from_str(include_str!(
            "../tests/upstream/expected/pull_talk_order.json"
        ))
        .expect("the web app's answers")
    }

    #[test]
    fn the_conversation_is_ordered_folded_and_counted_as_the_web_app_does_it() {
        let expected = expected();
        for case in expected["arranged"].as_array().expect("cases") {
            let talk = read(&case["activity"]);
            let asked = &case["asked"];
            let linked = asked["linked"]
                .as_str()
                .map(|anchor| resolve_anchor(&talk, anchor));
            let got = arrange(
                &talk,
                &Asked {
                    filter: Filter {
                        bots: asked["bots"] == true,
                        resolved: asked["resolved"] == true,
                    },
                    newest_first: asked["order"] == "newest",
                    shown: asked["shown"].as_u64().expect("shown") as usize,
                    folded: asked["folded"].as_u64().expect("folded") as usize,
                    linked: linked.as_deref(),
                    held: &[],
                },
            );
            let named = |indexes: &[usize]| -> Vec<&str> {
                indexes.iter().map(|&at| id(&talk.items[at])).collect()
            };
            let pinned: Vec<Value> = { got.pinned.iter() }
                .map(|one| {
                    json!({"id": id(&talk.items[one.item]), "below": one.below,
                        "again": one.asked_again})
                })
                .collect();
            let fold = got.fold.as_ref().map(|fold| {
                json!({"label": fold.label, "authors": fold.authors, "shown": named(&fold.shown),
                    "hidden": fold.hidden})
            });
            let ours = json!({
                "pinned": pinned, "open": named(&got.open), "recent": named(&got.recent),
                "hidden": got.hidden, "fold": fold, "primary": got.primary,
                "unresolved": got.unresolved, "loaded": got.loaded,
                "filteredOut": got.filtered_out,
            });
            assert_eq!(ours, case["out"], "{asked} on {}", case["activity"]);
        }
    }

    #[test]
    fn a_link_names_a_comment_as_the_web_app_reads_it() {
        for case in expected()["anchors"].as_array().expect("cases") {
            let url = case["url"].as_str().expect("an address");
            assert_eq!(json!(comment_anchor(url)), case["anchor"], "{url}");
        }
        for case in expected()["matches"].as_array().expect("cases") {
            let anchor = case["anchor"].as_str().expect("an anchor");
            let url = case["url"].as_str();
            assert_eq!(
                json!(anchor_matches(anchor, url)),
                case["matches"],
                "{anchor} {url:?}"
            );
        }
    }

    #[test]
    fn a_thread_with_an_open_field_is_not_paged_away() {
        let comment = |id: u32| {
            json!({"id": format!("c{id}"), "kind": "issue-comment", "author": {"login": "ada"},
                "body": "words", "createdAt": format!("2026-03-04T{id:02}:00:00Z")})
        };
        let talk = read(&json!({"comments": (1..=12).map(comment).collect::<Vec<_>>()}));
        let held = ["c1".to_owned()];
        let asked = Asked {
            filter: Filter::default(),
            newest_first: true,
            shown: PAGE,
            folded: FOLD_PAGE,
            linked: None,
            held: &held,
        };
        let got = arrange(&talk, &asked);
        let named: Vec<&str> = got.recent.iter().map(|&at| id(&talk.items[at])).collect();
        assert_eq!(named.len(), 11);
        assert_eq!((named[0], named[10]), ("c12", "c1"));
        assert_eq!(got.hidden, 1);
    }

    #[test]
    fn what_show_more_says() {
        assert_eq!(more_words(1), "Show 1 more conversation");
        assert_eq!(more_words(10), "Show 10 more conversations");
        assert_eq!(more_words(11), "Show 10 of 11 more conversations");
        assert_eq!(more_folded_words(21), "Show 20 of 21 more");
    }
}
