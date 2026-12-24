//! What was said on a pull request, as its page shows it and answers it (`PullRequestSummaryTab`,
//! `PullRequestComposer`): comments, line threads that can be replied to and resolved, reactions,
//! and which reviews may be given.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde::Deserialize;
use serde_json::Value;

use crate::Store;
use crate::commits::pulls::Detail;
use crate::device::set_aside_unless;
use crate::lenient;
use crate::pull_code::comments::Held;
use crate::pull_review;
use crate::pull_reviews;
use crate::pull_talk_order;
use crate::reactions::Reaction;
use crate::time::millis;
use crate::unsent::write_private;

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Actor {
    login: String,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Comment {
    id: String,
    kind: String,
    author: Option<Actor>,
    body: String,
    created_at: String,
    path: Option<String>,
    review_state: Option<String>,
    can_edit: Option<bool>,
    #[serde(deserialize_with = "lenient::rows")]
    reactions: Vec<Reaction>,
    url: Option<String>,
    /// Of a comment on a line: the review that posted it.
    review_url: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawThread {
    id: String,
    path: Option<String>,
    line: Option<u64>,
    side: Option<String>,
    is_resolved: bool,
    is_outdated: bool,
    can_resolve: Option<bool>,
    #[serde(deserialize_with = "lenient::rows")]
    comments: Vec<Comment>,
    comment_count: Option<u64>,
    next_comments_cursor: Option<String>,
    #[serde(deserialize_with = "lenient::rows")]
    snippet: Vec<Quoted>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Activity {
    #[serde(deserialize_with = "lenient::rows")]
    comments: Vec<Comment>,
    #[serde(deserialize_with = "lenient::rows")]
    review_threads: Vec<RawThread>,
    #[serde(deserialize_with = "lenient::rows")]
    overview_threads: Vec<RawThread>,
    #[serde(deserialize_with = "lenient::rows")]
    reactions: Vec<Reaction>,
    review_threads_truncated: Option<bool>,
    #[serde(deserialize_with = "lenient::rows")]
    commits: Vec<Commit>,
    comments_truncated: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Commit {
    committed_date: String,
}

/// A line of the code a thread is about.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Quoted {
    /// `added`, `deleted` or neither.
    pub kind: String,
    pub line: Option<u64>,
    pub text: String,
}

/// A comment on a line, as the review that posted it lists it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Posted {
    pub review_url: String,
    pub author: String,
    pub path: String,
    pub line: Option<u64>,
    /// The line is one of the old file.
    pub left: bool,
    pub body: String,
}

/// One comment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Remark {
    pub id: String,
    /// `issue-comment`, `review-comment` or `review`; empty inside a thread.
    pub kind: String,
    pub author: String,
    pub body: String,
    pub at: String,
    /// The file it is about.
    pub path: Option<String>,
    /// What a review concluded, as the host names it.
    pub review: Option<String>,
    /// The host's word on whether this person may rewrite it, where it has one.
    pub can_edit: Option<bool>,
    pub reactions: Vec<Reaction>,
    /// Where it is on the host.
    pub url: Option<String>,
}

/// Comments that answer each other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    /// `left` where the line is one of the old file.
    pub side: Option<String>,
    pub resolved: bool,
    pub outdated: bool,
    /// The host's word on this one, where it has one.
    pub can_resolve: Option<bool>,
    pub comments: Vec<Remark>,
    /// Also those the host left out.
    pub count: u64,
    /// Where the next of its comments are read from, where the host gives them in pages.
    pub cursor: Option<String>,
    /// The code it is about, where the host gives it.
    pub snippet: Vec<Quoted>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Comment(Remark),
    Thread(Thread),
}

/// Everything said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Talk {
    /// On the description.
    pub reactions: Vec<Reaction>,
    /// Oldest first.
    pub items: Vec<Item>,
    /// The line comments that name a review, in the host's order.
    pub posted: Vec<Posted>,
    /// No thread and no reply was left out, so a review without line comments posted none.
    pub threads_complete: bool,
    pub reviewed: crate::pull_checks::Reviewed,
    /// What each reviewer concluded last.
    pub outcomes: Vec<pull_reviews::Outcome>,
    /// Only the recent conversation was read: older reviews may be missing.
    pub truncated: bool,
    /// What [`pull_talk_order`] orders them by besides.
    pub facts: pull_talk_order::Facts,
}

fn remark(comment: Comment) -> Remark {
    Remark {
        id: comment.id,
        kind: comment.kind,
        author: comment
            .author
            .map_or_else(|| "ghost".to_owned(), |author| author.login),
        body: comment.body,
        at: comment.created_at,
        path: comment.path,
        review: comment.review_state,
        can_edit: comment.can_edit,
        reactions: comment.reactions,
        url: comment.url,
    }
}

/// An answer of `pullRequests.activity`, put together as the web app does
/// (`pullRequestConversationItems`): a thread's comments are shown in the thread only, and it
/// stands where its first one falls among the others, which keep the host's order. Comments
/// without words and without a verdict stay out.
#[must_use]
pub fn read(activity: &Value) -> Talk {
    let facts = pull_talk_order::facts(activity);
    let reviewed = crate::pull_checks::reviewed(activity);
    let activity = Activity::deserialize(activity).unwrap_or_default();
    let posted: Vec<Posted> = { activity.review_threads.iter() }
        .flat_map(|thread| {
            thread.comments.iter().filter_map(|comment| {
                Some(Posted {
                    review_url: comment.review_url.clone()?,
                    author: { comment.author.as_ref() }
                        .map_or_else(|| "ghost".to_owned(), |author| author.login.clone()),
                    path: thread.path.clone().unwrap_or_default(),
                    line: thread.line,
                    left: thread.side.as_deref() == Some("left"),
                    body: comment.body.clone(),
                })
            })
        })
        .collect();
    let threads_complete =
        activity.review_threads_truncated == Some(false) && { activity.review_threads.iter() }
            .all(|one| one.next_comments_cursor.is_none());
    let flat: HashMap<&str, &Comment> = { activity.comments.iter() }
        .map(|comment| (comment.id.as_str(), comment))
        .collect();
    let mut claimed: HashSet<String> = HashSet::new();
    let mut threads: Vec<Thread> = Vec::new();
    for thread in activity
        .review_threads
        .iter()
        .chain(&activity.overview_threads)
    {
        let mut comments: Vec<Remark> = { thread.comments.iter() }
            .map(|comment| match flat.get(comment.id.as_str()) {
                Some(&said) => remark(said.clone()),
                None => remark(Comment {
                    kind: "review-comment".to_owned(),
                    path: thread.path.clone(),
                    ..comment.clone()
                }),
            })
            .collect();
        if comments.is_empty() {
            continue;
        }
        comments.sort_by_key(|one| millis(&one.at));
        claimed.extend(comments.iter().map(|one| one.id.clone()));
        let held = comments.len() as u64;
        threads.push(Thread {
            id: thread.id.clone(),
            path: thread.path.clone(),
            line: thread.line,
            side: thread.side.clone(),
            resolved: thread.is_resolved,
            outdated: thread.is_outdated,
            can_resolve: thread.can_resolve,
            snippet: thread.snippet.clone(),
            count: thread.comment_count.unwrap_or(held).max(held),
            cursor: thread.next_comments_cursor.clone(),
            comments,
        });
    }
    threads.sort_by_key(|thread| thread.comments.first().map(|one| millis(&one.at)));
    let outcomes = pull_reviews::latest(
        activity.comments.iter().filter_map(|one| {
            Some(pull_reviews::Given {
                id: &one.id,
                login: one.author.as_ref().map(|author| author.login.as_str()),
                state: one.review_state.as_deref()?,
                at: &one.created_at,
            })
        }),
        { activity.commits.iter() }.map(|one| one.committed_date.as_str()),
    );
    let truncated = activity.comments_truncated;
    let mut threads = threads.into_iter().peekable();
    let mut items = Vec::new();
    let loose = { activity.comments.into_iter() }
        .filter(|comment| !claimed.contains(&comment.id))
        .filter(|comment| !comment.body.trim().is_empty() || comment.review_state.is_some());
    for comment in loose {
        let at = millis(&comment.created_at);
        let before =
            |thread: &Thread| { thread.comments.first() }.is_some_and(|one| millis(&one.at) < at);
        while let Some(thread) = threads.next_if(before) {
            items.push(Item::Thread(thread));
        }
        items.push(Item::Comment(remark(comment)));
    }
    items.extend(threads.map(Item::Thread));
    Talk {
        reactions: activity.reactions,
        items,
        posted,
        threads_complete,
        reviewed,
        outcomes,
        truncated,
        facts,
    }
}

/// Reads the next comments of a conversation.
pub const MORE: &str = "pullRequests.threadComments";

/// Puts an answer of [`MORE`], asked with `cursor`, into what was read of the activity. False
/// where the conversation is no longer at that place, or the answer cannot be read.
pub fn add_comments(activity: &mut Value, thread: &str, cursor: &str, answer: &Value) -> bool {
    let Some(more) = answer["comments"].as_array() else {
        return false;
    };
    for list in ["reviewThreads", "overviewThreads"] {
        let Some(found) = activity[list].as_array_mut().and_then(|threads| {
            threads
                .iter_mut()
                .find(|one| one["id"] == thread && one["nextCommentsCursor"] == cursor)
        }) else {
            continue;
        };
        let Some(comments) = found["comments"].as_array_mut() else {
            return false;
        };
        for comment in more {
            if !comments.iter().any(|one| one["id"] == comment["id"]) {
                comments.push(comment.clone());
            }
        }
        found["nextCommentsCursor"] = answer["nextCursor"].clone();
        return true;
    }
    false
}

/// Where the next comments of this thread are read from, in an activity as it was read.
#[must_use]
pub fn cursor_of(activity: &Value, thread: &str) -> Option<String> {
    let lists = ["reviewThreads", "overviewThreads"];
    let mut threads = lists.iter().filter_map(|list| activity[list].as_array());
    let found = threads.find_map(|list| list.iter().find(|one| one["id"] == thread))?;
    found["nextCommentsCursor"].as_str().map(str::to_owned)
}

/// What was read with [`MORE`], by thread: an activity has only the first comments of each, and
/// is given these again.
#[derive(Clone, Debug, Default)]
pub struct Loaded(BTreeMap<String, Rest>);

#[derive(Clone, Debug, Default)]
struct Rest {
    comments: Vec<Value>,
    next: Value,
}

impl Loaded {
    /// Holds on to an answer of [`MORE`].
    pub fn keep(&mut self, thread: &str, answer: &Value) {
        let Some(more) = answer["comments"].as_array() else {
            return;
        };
        let rest = self.0.entry(thread.to_owned()).or_default();
        for comment in more {
            let mut held = rest.comments.iter_mut();
            match held.find(|one| one["id"] == comment["id"]) {
                Some(held) => held.clone_from(comment),
                None => rest.comments.push(comment.clone()),
            }
        }
        rest.next = answer["nextCursor"].clone();
    }

    /// Adds what is held to a newly read activity, as the web app keeps its loaded pages.
    pub fn put(&self, activity: &mut Value) {
        for list in ["reviewThreads", "overviewThreads"] {
            let Some(threads) = activity[list].as_array_mut() else {
                continue;
            };
            for thread in threads {
                let Some(rest) = thread["id"].as_str().and_then(|id| self.0.get(id)) else {
                    continue;
                };
                // Without a cursor the first page is the whole of it.
                if !thread["nextCommentsCursor"].is_string() {
                    continue;
                }
                let count = thread["commentCount"].as_u64();
                let Some(comments) = thread["comments"].as_array_mut() else {
                    continue;
                };
                for comment in &rest.comments {
                    if !comments.iter().any(|one| one["id"] == comment["id"]) {
                        comments.push(comment.clone());
                    }
                }
                let held = comments.len() as u64;
                // Read to its end: offered again from the start only where more have come since.
                if rest.next.is_string() || count.is_none_or(|count| count <= held) {
                    thread["nextCommentsCursor"] = rest.next.clone();
                }
            }
        }
    }

    fn comment(&mut self, id: &str) -> Option<&mut Value> {
        let mut all = self.0.values_mut().flat_map(|rest| &mut rest.comments);
        all.find(|one| one["id"] == id)
    }

    /// The host took new words for this comment.
    pub fn edit(&mut self, id: &str, body: &str) {
        if let Some(comment) = self.comment(id) {
            comment["body"] = body.into();
        }
    }

    /// The host took a reaction to this comment, or its taking back.
    pub fn react(&mut self, id: &str, content: &str, wanted: bool) {
        let Some(comment) = self.comment(id) else {
            return;
        };
        let read = Vec::<Reaction>::deserialize(&comment["reactions"]).unwrap_or_default();
        let now = crate::reactions::with_pressed(&read, &[(content, wanted)]);
        if let Ok(now) = serde_json::to_value(now) {
            comment["reactions"] = now;
        }
    }

    /// The host no longer has this comment.
    pub fn forget(&mut self, id: &str) {
        for rest in self.0.values_mut() {
            rest.comments.retain(|one| one["id"] != id);
        }
    }
}

/// The thread this comment is in; none where it stands alone.
#[must_use]
pub fn thread_of<'a>(talk: &'a Talk, id: &str) -> Option<&'a Thread> {
    talk.items.iter().find_map(|item| match item {
        Item::Thread(thread) => (thread.comments.iter())
            .any(|one| one.id == id)
            .then_some(thread),
        Item::Comment(_) => None,
    })
}

/// Whether a comment of this thread that was not read may be on a page not yet read.
#[must_use]
pub fn may_be_ahead(talk: &Talk, thread: Option<&str>) -> bool {
    thread.is_some_and(|id| {
        talk.items
            .iter()
            .any(|item| matches!(item, Item::Thread(one) if one.id == id && one.cursor.is_some()))
    })
}

/// The words of this comment, wherever it stands.
#[must_use]
pub fn body_of(talk: &Talk, id: &str) -> Option<String> {
    let mut all = talk.items.iter().flat_map(|item| match item {
        Item::Comment(one) => std::slice::from_ref(one),
        Item::Thread(thread) => &thread.comments,
    });
    all.find(|one| one.id == id).map(|one| one.body.clone())
}

const DRAFTS: &str = "pull-drafts.json";

/// A comment and a review written and not sent; the two are kept apart.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    /// The comment's words.
    pub text: String,
    /// The review's summary; none in a file written before the two were kept apart.
    #[serde(default)]
    pub summary: Option<String>,
    /// The verdict chosen for it, so that it does not come back as another one.
    #[serde(default)]
    pub mode: Option<String>,
    /// Comments on lines that wait for the review.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<Held>,
    /// The summary was in a review that a host may have taken in part.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub summary_unsure: bool,
    /// The comment's words went out and nothing was heard of them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub text_unsure: bool,
    /// The same of replies, by thread.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub replies_unsure: BTreeSet<String>,
    /// The same of a review that the host takes in one step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub review_unsure: bool,
    /// Replies being written, by thread.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub replies: BTreeMap<String, String>,
    /// The thread whose reply field is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replying: Option<String>,
    /// Comments being rewritten, by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub edits: BTreeMap<String, Edited>,
    /// The comment whose field is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editing: Option<String>,
}

/// A comment being rewritten, as it is written down.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Edited {
    pub words: String,
    /// What the host had when the rewriting began.
    pub from: String,
    /// The thread the comment is in, which says where it is read.
    pub thread: Option<String>,
    /// What the host was found to have instead: shown again before anything goes over it.
    pub changed: Option<String>,
}

/// One server's drafts, by page.
pub type Drafts = BTreeMap<String, Draft>;

/// What a page is kept under. A forge takes its host and repository in letters of either size, and
/// a link writes them in others than the list does (`pullRequestReviewKey`).
#[must_use]
pub fn page_key(project: &str, host: Option<&str>, repository: &str, number: u64) -> String {
    let place = format!("{}/{repository}", host.unwrap_or_default()).to_lowercase();
    format!("{project}:{place}#{number}")
}

/// The key of a file written while each way of writing it had its own.
fn folded(key: &str) -> String {
    let host = key.split_once('/').map_or(key, |(before, _)| before);
    // The project's id has its colons too, and the host may have a port.
    let mut colon = host.rfind(':');
    if let Some(at) = colon
        && at + 1 < host.len()
        && host[at + 1..].bytes().all(|byte| byte.is_ascii_digit())
    {
        colon = host[..at].rfind(':');
    }
    let place = colon.map_or(0, |at| at + 1);
    format!("{}{}", &key[..place], key[place..].to_lowercase())
}

/// Both texts, or one where the other is the same or empty.
fn both(one: &mut String, other: String) {
    if one.trim().is_empty() {
        *one = other;
    } else if !other.trim().is_empty() && one.trim() != other.trim() {
        one.push_str("\n\n");
        one.push_str(&other);
    }
}

impl Draft {
    /// Takes in another of the same pull request; no word of either is lost.
    fn take_in(&mut self, other: Self) {
        both(&mut self.text, other.text);
        both(
            self.summary.get_or_insert_default(),
            other.summary.unwrap_or_default(),
        );
        // Two verdicts are none: neither approves nor asks for changes by itself.
        self.mode = match (self.mode.take(), other.mode) {
            (Some(one), Some(two)) => (one == two).then_some(one),
            (one, two) => one.or(two),
        };
        for mut comment in other.comments {
            // The same words on the same lines wait once, and what is in doubt of one is of both.
            let same = |one: &&mut Held| {
                one.path == comment.path
                    && one.old_path == comment.old_path
                    && one.position == comment.position
                    && one.start_position == comment.start_position
                    && one.body == comment.body
                    && one.head == comment.head
            };
            if let Some(one) = self.comments.iter_mut().find(same) {
                if comment.unsure && !one.unsure {
                    (one.unsure, one.known) = (true, comment.known);
                }
                continue;
            }
            // Each draft counted its own from the start (`held-1`), and one is taken out by its id.
            let ids = { self.comments.iter() }
                .filter_map(|one| one.id.strip_prefix("held-")?.parse::<u64>().ok());
            comment.id = format!("held-{}", ids.max().unwrap_or(0) + 1);
            self.comments.push(comment);
        }
        self.summary_unsure |= other.summary_unsure;
        self.text_unsure |= other.text_unsure;
        self.review_unsure |= other.review_unsure;
        self.replies_unsure.extend(other.replies_unsure);
        for (thread, words) in other.replies {
            both(self.replies.entry(thread).or_default(), words);
        }
        self.replying = self.replying.take().or(other.replying);
        for (id, edit) in other.edits {
            match self.edits.entry(id) {
                Entry::Vacant(free) => {
                    free.insert(edit);
                }
                Entry::Occupied(mut held) => both(&mut held.get_mut().words, edit.words),
            }
        }
        self.editing = self.editing.take().or(other.editing);
    }
}

impl Store {
    fn all_pull_drafts(&self) -> BTreeMap<String, Drafts> {
        let text = std::fs::read_to_string(self.folder().join(DRAFTS));
        text.ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn write_pull_drafts(&self, all: &BTreeMap<String, Drafts>) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(all).map_err(std::io::Error::other)?;
        // JSON of another shape reads as no drafts at all: it is kept for the person.
        set_aside_unless(&self.folder().join(DRAFTS), |old| {
            serde_json::from_slice::<BTreeMap<String, Drafts>>(old).is_ok()
        })?;
        write_private(self.folder(), DRAFTS, &bytes)
    }

    /// The drafts of this server's pull requests.
    #[must_use]
    pub fn pull_drafts(&self, environment: &str) -> Drafts {
        let mut drafts = self
            .all_pull_drafts()
            .remove(environment)
            .unwrap_or_default();
        for draft in drafts.values_mut() {
            // There the one text was the summary wherever a verdict had been chosen: as a
            // comment it would leave the verdict to go without its words.
            let verdict = matches!(draft.mode.as_deref(), Some("approve" | "request-changes"));
            if draft.summary.is_none() {
                let summary = verdict.then(|| std::mem::take(&mut draft.text));
                draft.summary = Some(summary.unwrap_or_default());
            }
        }
        let mut by_page = Drafts::new();
        for (key, draft) in drafts {
            match by_page.entry(folded(&key)) {
                Entry::Vacant(free) => {
                    free.insert(draft);
                }
                Entry::Occupied(mut held) => held.get_mut().take_in(draft),
            }
        }
        by_page
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_pull_drafts(&self, environment: &str, drafts: &Drafts) -> std::io::Result<()> {
        let mut all = self.all_pull_drafts();
        all.insert(environment.to_owned(), drafts.clone());
        all.retain(|_, drafts| !drafts.is_empty());
        self.write_pull_drafts(&all)
    }

    /// Throws away the drafts of a server that is removed.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn forget_pull_drafts(&self, environment: &str) -> std::io::Result<()> {
        let mut all = self.all_pull_drafts();
        if all.remove(environment).is_none() {
            return Ok(());
        }
        self.write_pull_drafts(&all)
    }
}

/// Which of the three the composer offers, in its order. `comment` is offered wherever a plain
/// remark or a commented review can be sent.
#[must_use]
pub fn modes(detail: &Detail) -> Vec<&'static str> {
    let verdicts = verdicts(detail);
    ["comment", "approve", "request-changes"]
        .into_iter()
        .filter(|mode| {
            (*mode == "comment" && can_comment(detail)) || verdicts.iter().any(|one| one == mode)
        })
        .collect()
}

#[must_use]
pub fn can_comment(detail: &Detail) -> bool {
    detail.capabilities.comment && detail.viewer_permissions.comment
}

fn verdicts(detail: &Detail) -> Vec<&str> {
    { detail.capabilities.review.verdicts.iter() }
        .filter(|one| detail.viewer_permissions.verdicts.contains(one))
        .map(String::as_str)
        .collect()
}

/// Whether the composer's words are a review's summary and go as a review: under a verdict,
/// where no plain comment can be made, and once a summary has been started
/// (`PullRequestComposer`'s `sendsReview`).
#[must_use]
pub fn sends_review(detail: &Detail, mode: Option<&str>, summary_started: bool) -> bool {
    mode != Some("comment")
        || !can_comment(detail)
        || (summary_started && verdicts(detail).contains(&"comment"))
}

/// What "with comment" also does to the pull request: close it, or open it again.
#[must_use]
pub fn follow_up(detail: &Detail) -> Option<&'static str> {
    ["close", "reopen"]
        .into_iter()
        .find(|action| pull_review::can_perform(detail, action))
}

/// An approval takes no words; the others do. (Line comments that would do instead are not
/// written from this page.)
#[must_use]
pub fn can_send(mode: &str, body: &str) -> bool {
    mode == "approve" || !body.trim().is_empty()
}

/// Whether the review can be sent, with `held` comments on lines waiting for it
/// (`canSubmitReview`). Forgejo wants a summary with requested changes even so.
#[must_use]
pub fn can_send_review(mode: &str, body: &str, held: usize, provider: &str) -> bool {
    if mode == "request-changes" && provider == "forgejo" {
        return can_send(mode, body);
    }
    can_send(mode, body) || held > 0
}

#[must_use]
pub fn can_reply(detail: &Detail) -> bool {
    detail.capabilities.review.reply && detail.viewer_permissions.comment
}

#[must_use]
pub fn can_resolve(detail: &Detail, thread: &Thread) -> bool {
    detail.capabilities.review.resolve
        && detail.viewer_permissions.resolve
        && thread.can_resolve != Some(false)
}

/// `canEditPullRequestComment`.
#[must_use]
pub fn can_edit(detail: &Detail, one: &Remark) -> bool {
    let host_edits = detail
        .capabilities
        .edit
        .as_ref()
        .is_some_and(|edit| edit.comment);
    let words = matches!(comment_kind(one), "issue-comment" | "review-comment");
    let own = || {
        let same = |viewer: &str| viewer.trim().to_lowercase() == one.author.trim().to_lowercase();
        detail.viewer.as_deref().is_some_and(same)
    };
    host_edits && words && one.can_edit.unwrap_or_else(own)
}

/// What kind a comment is; inside a thread it is a review's.
#[must_use]
pub fn comment_kind(one: &Remark) -> &str {
    if one.kind.is_empty() {
        "review-comment"
    } else {
        &one.kind
    }
}

/// Whether reactions can be put on a comment of this kind.
#[must_use]
pub fn can_react(detail: &Detail, kind: &str) -> bool {
    detail.capabilities.reactions == Some(true)
        && !(detail.provider == "gitcafe" && kind == "review")
}

/// What is said once a review is in.
#[must_use]
pub fn sent_words(mode: &str) -> &'static str {
    if mode == "request-changes" {
        "Changes requested"
    } else {
        "Review submitted"
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn two_drafts_of_one_pull_request_become_one_with_every_word() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let line = |id: &str, line: u32, body: &str| {
            json!({"id": id, "path": "lamp.rs", "body": body,
                "position": {"kind": "added", "newLine": line}})
        };
        let mut doubted = line("held-1", 9, "Same");
        (doubted["unsure"], doubted["known"]) = (json!(true), json!(["t9"]));
        let kept = json!({"here": {
            "project:one:GitHub.com/Harbour/Lighthouse#7": {"text": "From the list",
                "summary": "Good", "mode": "approve",
                "comments": [line("held-1", 4, "Dim"), line("held-2", 9, "Same")],
                "replies": {"t1": "Yes"}, "replying": "t1",
                "edits": {"c1": {"words": "new", "from": "old"}}},
            "project:one:github.com/harbour/lighthouse#7": {"text": "From a link",
                "summary": "Good", "mode": "request-changes", "text_unsure": true,
                "comments": [doubted, line("held-2", 4, "Bright")],
                "replies": {"t1": "No", "t2": "Later"}},
            "Project:Two:Git.corp:8443/A/B#7": {"text": "Another one", "summary": ""},
            "project:one:/Harbour/Lighthouse#7": {"text": "No host", "summary": ""},
        }});
        std::fs::write(folder.path().join(DRAFTS), kept.to_string()).expect("written");
        let drafts = store.pull_drafts("here");
        let page = |host, repository| page_key("project:one", host, repository, 7);
        let one = &drafts[&page(Some("github.com"), "Harbour/lighthouse")];
        assert_eq!(one.text, "From the list\n\nFrom a link");
        assert_eq!(one.summary.as_deref(), Some("Good"));
        assert_eq!(one.mode, None, "the two verdicts do not agree");
        assert!(one.text_unsure);
        let held = { one.comments.iter() }.map(|one| (one.id.as_str(), one.body.as_str()));
        let held: Vec<_> = held.collect();
        let each = [("held-1", "Dim"), ("held-2", "Same"), ("held-3", "Bright")];
        assert_eq!(held, each, "each has an id of its own");
        let doubts: Vec<_> = one.comments.iter().map(|one| one.unsure).collect();
        assert_eq!(doubts, [false, true, false]);
        assert_eq!(
            one.comments[1].known.as_deref(),
            Some(&["t9".to_owned()][..])
        );
        assert_eq!(one.replies["t1"], "Yes\n\nNo");
        assert_eq!(one.replies["t2"], "Later");
        assert_eq!(one.edits["c1"].words, "new");
        assert_eq!(drafts[&page(None, "harbour/lighthouse")].text, "No host");
        let port = page_key("Project:Two", Some("git.corp:8443"), "a/b", 7);
        assert_eq!(drafts[&port].text, "Another one");
        assert_eq!(drafts.len(), 3);
        // Written and read again it is the same.
        store.keep_pull_drafts("here", &drafts).expect("kept");
        assert_eq!(store.pull_drafts("here"), drafts);
    }

    #[test]
    fn drafts_of_another_shape_are_set_aside_before_they_are_written_over() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let other =
            r#"{"here":{"project:one:github.com/keeper/lamp#7":{"text":"Trim it","mode":7}}}"#;
        std::fs::write(folder.path().join(DRAFTS), other).expect("written");
        assert_eq!(store.pull_drafts("here"), Drafts::new());
        let draft = Draft {
            text: "Another word".to_owned(),
            ..Draft::default()
        };
        let drafts = [(page_key("project:one", None, "keeper/lamp", 8), draft)].into();
        store.keep_pull_drafts("here", &drafts).expect("kept");
        let bad = std::fs::read_to_string(folder.path().join(format!("{DRAFTS}.bad")));
        assert_eq!(bad.expect("what stood there"), other);
    }

    #[test]
    fn a_threads_comments_are_placed_as_the_web_app_places_them() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/pull_talk.json"))
                .expect("the web app's answers");
        for case in cases.as_array().expect("cases") {
            let talk = read(&case["activity"]);
            let items: Vec<Value> = { talk.items.iter() }
                .map(|item| match item {
                    Item::Comment(one) => json!(one.id),
                    Item::Thread(thread) => {
                        let ids: Vec<&str> =
                            thread.comments.iter().map(|one| one.id.as_str()).collect();
                        json!({"thread": thread.id, "comments": ids})
                    }
                })
                .collect();
            assert_eq!(json!(items), case["items"], "{}", case["activity"]);
        }
    }

    #[test]
    fn what_was_said_is_in_order_with_its_threads() {
        let talk = read(&json!({
            "reactions": [{"content": "heart", "count": 1}],
            "comments": [
                {"id": "c2", "kind": "issue-comment", "author": {"login": "bea"}, "body": "Later",
                    "createdAt": "2026-01-03T00:00:00Z"},
                {"id": "r", "kind": "review", "body": "", "reviewState": "APPROVED",
                    "createdAt": "2026-01-01T00:00:00Z"},
                {"id": "e", "body": " ", "createdAt": "2026-01-01T00:00:00Z"},
            ],
            "reviewThreads": [{"id": "t1", "path": "a.rs", "line": 4, "isResolved": true,
                "commentCount": 7, "comments": [{"id": "n", "author": null, "body": "First",
                    "createdAt": "2026-01-02T00:00:00Z"}]}],
        }));
        let ids: Vec<&str> = talk
            .items
            .iter()
            .map(|item| match item {
                Item::Comment(one) => one.id.as_str(),
                Item::Thread(one) => one.id.as_str(),
            })
            .collect();
        assert_eq!(ids, ["t1", "c2", "r"]);
        assert_eq!(talk.reactions.len(), 1);
        let Item::Thread(thread) = &talk.items[0] else {
            panic!("a thread")
        };
        assert!(thread.resolved);
        assert_eq!(thread.count, 7);
        assert_eq!(thread.comments[0].author, "ghost");
    }

    fn detail(value: Value) -> Detail {
        serde_json::from_value(value).expect("a detail")
    }

    #[test]
    fn the_verdicts_are_those_the_host_and_the_person_both_have() {
        let one = detail(json!({
            "capabilities": {"comment": true,
                "review": {"verdicts": ["approve", "request-changes"], "reply": true,
                    "resolve": true}},
            "viewerPermissions": {"comment": true, "resolve": false, "verdicts": ["approve"]},
        }));
        assert_eq!(modes(&one), ["comment", "approve"]);
        assert!(can_reply(&one));
        assert!(!can_resolve(&one, &Thread::default()));
        assert!(can_send("approve", " "));
        assert!(!can_send("comment", " "));
        assert!(!can_send("request-changes", ""));
        let none = detail(json!({"capabilities": {}, "viewerPermissions": {}}));
        assert!(modes(&none).is_empty());
    }
}
