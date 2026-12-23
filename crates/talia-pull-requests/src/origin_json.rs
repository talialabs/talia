//! Cursor Origin's answers (`originPullRequests.ts`), read as upstream reads
//! them: 64-bit numbers may be strings, and most fields may be missing.

use std::collections::HashMap;

use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};

use crate::diff::quoted;
use crate::github::rows::ListRow;

/// Stands in for a time Origin left out, so that a row still sorts.
pub(crate) const UNKNOWN_TIME: &str = "1970-01-01T00:00:00.000Z";

/// A number, or a string of one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Int(pub i64);

impl<'de> Deserialize<'de> for Int {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(from)?;
        let number = match &value {
            Value::Number(number) => number.as_i64().or_else(|| {
                let number = number.as_f64().filter(|number| number.fract() == 0.0)?;
                Some(number as i64)
            }),
            Value::String(text) => talia_prims::js::trim(text).parse().ok(),
            _ => None,
        };
        number
            .map(Self)
            .ok_or_else(|| serde::de::Error::custom("not a whole number"))
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    id: Option<String>,
    email: Option<String>,
    display_name: Option<String>,
    handle: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Robot {
    id: Option<String>,
    display_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Actor {
    user: Option<User>,
    app: Option<Robot>,
    service_account: Option<Robot>,
}

/// The pictures of people by their ids. The API leaves them out; `origin`
/// prints them.
pub(crate) type Avatars = HashMap<String, String>;

fn full(text: Option<&String>) -> Option<&str> {
    let text = talia_prims::js::trim(text?);
    (!text.is_empty()).then_some(text)
}

impl Actor {
    /// The id the picture is known by.
    pub(crate) fn id(&self) -> Option<&str> {
        full(self.user.as_ref().and_then(|user| user.id.as_ref()))
            .or_else(|| full(self.app.as_ref().and_then(|app| app.id.as_ref())))
            .or_else(|| full(self.service_account.as_ref().and_then(|it| it.id.as_ref())))
    }

    /// `originActor`
    fn shown(&self, avatars: &Avatars) -> Option<Value> {
        let avatar = self.id().and_then(|id| avatars.get(id));
        let avatar = avatar.filter(|url| !url.is_empty());
        if let Some(user) = &self.user {
            let login = full(user.handle.as_ref())
                .or_else(|| full(user.email.as_ref()))
                .or_else(|| full(user.display_name.as_ref()));
            if let Some(login) = login {
                return Some(json!({
                    "login": login,
                    "name": user.display_name,
                    "avatarUrl": avatar,
                }));
            }
        }
        let robot = self.app.as_ref().or(self.service_account.as_ref())?;
        let name = full(robot.display_name.as_ref()).or_else(|| full(robot.id.as_ref()))?;
        Some(json!({ "login": name, "name": name, "avatarUrl": avatar, "isBot": true }))
    }
}

pub(crate) fn actor(actor: Option<&Actor>, avatars: &Avatars) -> Value {
    json!(actor.and_then(|actor| actor.shown(avatars)))
}

/// Every id with a picture anywhere in what `origin … --json` printed.
pub(crate) fn avatars_in(printed: &Value, into: &mut Avatars) {
    match printed {
        Value::Array(items) => items.iter().for_each(|item| avatars_in(item, into)),
        Value::Object(record) => {
            if let (Some(id), Some(url)) = (
                record.get("id").and_then(Value::as_str),
                record.get("avatarUrl").and_then(Value::as_str),
            ) {
                into.insert(id.to_owned(), talia_prims::js::trim(url).to_owned());
            }
            record.values().for_each(|child| avatars_in(child, into));
        }
        _ => {}
    }
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Ref {
    #[serde(rename = "ref")]
    pub name: String,
    pub sha: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct Label {
    name: String,
    color: Option<String>,
    description: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeCommit {
    state: Option<String>,
    base_sha: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Version {
    head_sha: Option<String>,
    base_sha: Option<String>,
    potential_merge_commit: Option<MergeCommit>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Pull {
    number: Int,
    state: Option<String>,
    draft: Option<bool>,
    merged: Option<bool>,
    pub title: String,
    pub body: Option<String>,
    pub head: Ref,
    pub base: Ref,
    pub author: Option<Actor>,
    created_at: Option<String>,
    updated_at: Option<String>,
    closed_at: Option<String>,
    merged_at: Option<String>,
    additions: Option<Int>,
    deletions: Option<Int>,
    changed_files: Option<Int>,
    labels: Option<Vec<Label>>,
    pub web_url: String,
    version: Option<Version>,
}

fn count(number: Option<Int>) -> i64 {
    number.map_or(0, |number| number.0)
}

/// `||` of JavaScript: neither a missing nor an empty text.
fn there(text: Option<&String>) -> Option<&str> {
    text.map(String::as_str).filter(|text| !text.is_empty())
}

impl Pull {
    pub(crate) fn number(&self) -> u64 {
        u64::try_from(self.number.0).unwrap_or_default()
    }

    pub(crate) fn state(&self) -> &'static str {
        let state = self.state.as_deref();
        let merged = self.merged == Some(true) || there(self.merged_at.as_ref()).is_some();
        if merged || state == Some("merged") {
            "merged"
        } else if state == Some("closed") {
            "closed"
        } else {
            "open"
        }
    }

    pub(crate) fn is_draft(&self) -> bool {
        self.draft == Some(true)
    }

    pub(crate) fn head_sha(&self) -> Option<&str> {
        there(self.head.sha.as_ref())
    }

    pub(crate) fn changed_files(&self) -> i64 {
        count(self.changed_files)
    }

    pub(crate) fn said_updated_at(&self) -> Option<&str> {
        full(self.updated_at.as_ref())
    }

    pub(crate) fn updated_at(&self) -> &str {
        self.said_updated_at()
            .or_else(|| full(self.created_at.as_ref()))
            .unwrap_or(UNKNOWN_TIME)
    }

    pub(crate) fn closed_at(&self) -> Option<&str> {
        full(self.closed_at.as_ref())
    }

    pub(crate) fn merged_at(&self) -> Option<&str> {
        full(self.merged_at.as_ref())
    }

    /// The commits its files compare, which a push changes (`versionKey`).
    pub(crate) fn version_key(&self) -> Option<String> {
        let version = self.version.as_ref();
        let head = version.and_then(|version| version.head_sha.as_ref());
        let base = version.and_then(|version| version.base_sha.as_ref());
        let head = there(head.or(self.head.sha.as_ref()))?;
        let base = there(base.or(self.base.sha.as_ref()))?;
        Some(format!("{base}...{head}"))
    }

    /// The base that Origin prepared the merge for.
    pub(crate) fn prepared_base(&self) -> Option<&str> {
        let version = self.version.as_ref()?;
        let commit = version.potential_merge_commit.as_ref();
        let base = commit.and_then(|commit| commit.base_sha.as_ref());
        base.or(version.base_sha.as_ref()).map(String::as_str)
    }

    /// `preparedMergeability`: whether the merge Origin prepared for this head
    /// is without conflicts.
    pub(crate) fn prepared_mergeability(&self) -> &'static str {
        let Some(version) = &self.version else {
            return "unknown";
        };
        // A version still being built for a new head answers for the old one.
        if self.head_sha().is_none() || version.head_sha != self.head.sha {
            return "unknown";
        }
        let commit = version.potential_merge_commit.as_ref();
        match commit.and_then(|commit| commit.state.as_deref()) {
            Some("prepared") => "mergeable",
            Some("merge_conflict") => "conflicting",
            _ => "unknown",
        }
    }

    /// What the list and the detail say alike.
    pub(crate) fn fields(&self, avatars: &Avatars) -> Map<String, Value> {
        let created = full(self.created_at.as_ref()).unwrap_or_else(|| self.updated_at());
        let labels = self.labels.iter().flatten().map(|label| {
            let color = label.color.as_deref().unwrap_or_default();
            let color = color.strip_prefix('#').unwrap_or(color);
            json!({
                "name": label.name,
                "color": if color.is_empty() { "888888" } else { color },
                "description": label.description,
            })
        });
        let labels: Vec<Value> = labels.collect();
        let fields = json!({
            "title": self.title,
            "url": self.web_url,
            "author": actor(self.author.as_ref(), avatars),
            "headBranch": self.head.name,
            "baseBranch": self.base.name,
            "state": self.state(),
            "isDraft": self.is_draft(),
            // Only the detail can afford to compare it with its base.
            "mergeability": "unknown",
            "additions": count(self.additions),
            "deletions": count(self.deletions),
            "createdAt": created,
            "labels": labels,
        });
        match fields {
            Value::Object(fields) => fields,
            _ => Map::new(),
        }
    }

    pub(crate) fn row(&self, avatars: &Avatars) -> ListRow {
        ListRow {
            repository: None,
            number: self.number(),
            node_id: None,
            updated_at: self.updated_at().to_owned(),
            is_draft: self.is_draft(),
            review_decision: None,
            checks_state: None,
            requested: Vec::new(),
            team_requested: false,
            stack: None,
            fields: self.fields(avatars),
        }
    }
}

/// A list of the API, a page at a time.
pub(crate) trait Paged {
    type Item;
    fn taken(self) -> (Vec<Self::Item>, Option<String>);
}

macro_rules! paged {
    ($page:ident, $items:ident, $item:ty) => {
        #[derive(Debug, Deserialize)]
        #[serde(rename_all = "camelCase")]
        pub(crate) struct $page {
            $items: Option<Vec<$item>>,
            next_page_token: Option<String>,
        }

        impl Paged for $page {
            type Item = $item;
            fn taken(self) -> (Vec<$item>, Option<String>) {
                let next = self.next_page_token.filter(|token| !token.is_empty());
                (self.$items.unwrap_or_default(), next)
            }
        }
    };
}

paged!(Pulls, pull_requests, Pull);
paged!(Comments, comments, Comment);
paged!(Reviews, reviews, Review);
paged!(Commits, commits, Commit);
paged!(Files, files, File);
paged!(CheckRuns, check_runs, CheckRun);

#[derive(Debug, Deserialize)]
struct Owner {
    slug: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Repo {
    name: String,
    full_name: Option<String>,
    owner: Option<Owner>,
    pub default_branch: Option<String>,
    clone_url: Option<String>,
    allow_merge_commit: Option<bool>,
    allow_squash_merge: Option<bool>,
}

impl Repo {
    /// The address it is cloned by. Origin has none for SSH, and `origin auth
    /// login` sets git up for HTTPS, which stands for both.
    pub(crate) fn clone_url(self, asked: &str) -> String {
        let named = self.full_name.unwrap_or_else(|| match self.owner {
            Some(owner) => format!("{}/{}", owner.slug, self.name),
            None => asked.to_owned(),
        });
        self.clone_url
            .unwrap_or_else(|| format!("https://{}/{named}.git", crate::origin::HOST))
    }

    /// Which merges it takes; one that could not be read is taken to take
    /// them, and Origin refuses what it does not.
    pub(crate) fn merges(settings: Option<&Self>) -> Value {
        let merge = settings.and_then(|it| it.allow_merge_commit);
        let squash = settings.and_then(|it| it.allow_squash_merge);
        json!({
            "merge": merge.unwrap_or(true),
            "squash": squash.unwrap_or(true),
            "rebase": false,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadVersion {
    head_sha: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String,
    version: Option<ThreadVersion>,
    path: Option<String>,
    side: Option<String>,
    start_line: Option<Int>,
    end_line: Option<Int>,
    resolved_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Comment {
    id: String,
    thread: Option<Thread>,
    body: Option<String>,
    pub author: Option<Actor>,
    created_at: String,
    updated_at: Option<String>,
}

impl Comment {
    fn edited_at(&self) -> Option<&str> {
        there(self.updated_at.as_ref()).filter(|at| *at != self.created_at)
    }

    fn said(&self, avatars: &Avatars) -> Value {
        json!({
            "id": self.id,
            "author": actor(self.author.as_ref(), avatars),
            "body": self.body.as_deref().unwrap_or_default(),
            "createdAt": self.created_at,
            "editedAt": self.edited_at(),
            "url": null,
        })
    }

    /// Its thread on a line of code, with the file it is in.
    fn on_code(&self) -> Option<(&Thread, &str)> {
        let thread = self.thread.as_ref()?;
        Some((thread, there(thread.path.as_ref())?))
    }

    /// It as an entry of the conversation, unless it is on a line of code.
    pub(crate) fn listed(&self, avatars: &Avatars) -> Option<Value> {
        if self.on_code().is_some() {
            return None;
        }
        let mut said = self.said(avatars);
        said["kind"] = json!("issue-comment");
        said["path"] = Value::Null;
        said["reviewState"] = Value::Null;
        Some(said)
    }
}

/// `toThreads`: the threads on lines of code, as their first comments came.
pub(crate) fn threads(comments: &[Comment], avatars: &Avatars, head: Option<&str>) -> Vec<Value> {
    let mut found: IndexMap<&str, (Value, Vec<Value>)> = IndexMap::new();
    for comment in comments {
        let Some((thread, path)) = comment.on_code() else {
            continue;
        };
        let (_, said) = found.entry(&thread.id).or_insert_with(|| {
            let line = thread.end_line.or(thread.start_line).map(|line| line.0);
            // Origin leaves a thread at the version it was written on.
            let version = thread.version.as_ref();
            let version = there(version.and_then(|version| version.head_sha.as_ref()));
            let outdated = head.is_some() && version.is_some() && version != head;
            let shown = json!({
                "id": thread.id,
                "path": path,
                "line": line.filter(|line| *line > 0),
                "side": if thread.side.as_deref() == Some("left") { "left" } else { "right" },
                "isResolved": there(thread.resolved_at.as_ref()).is_some(),
                "isOutdated": outdated,
            });
            (shown, Vec::new())
        });
        said.push(comment.said(avatars));
    }
    let threads = found.into_values().map(|(mut thread, said)| {
        thread["comments"] = json!(said);
        thread
    });
    threads.collect()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dismissal {
    dismissed_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    id: String,
    pub author: Option<Actor>,
    verdict: Option<String>,
    body: Option<String>,
    submitted_at: String,
    dismissal: Option<Dismissal>,
}

impl Review {
    pub(crate) fn listed(&self, avatars: &Avatars) -> Value {
        let dismissal = self.dismissal.as_ref();
        let dismissed = there(dismissal.and_then(|it| it.dismissed_at.as_ref())).is_some();
        let state = match self.verdict.as_deref() {
            _ if dismissed => "DISMISSED",
            Some("approve") => "APPROVED",
            Some("request_changes") => "CHANGES_REQUESTED",
            _ => "COMMENTED",
        };
        json!({
            "id": self.id,
            "kind": "review",
            "author": actor(self.author.as_ref(), avatars),
            "body": self.body.as_deref().unwrap_or_default(),
            "createdAt": self.submitted_at,
            "url": null,
            "path": null,
            "reviewState": state,
        })
    }
}

#[derive(Debug, Deserialize)]
struct Person {
    date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CommitText {
    author: Option<Person>,
    committer: Option<Person>,
    message: String,
}

#[derive(Debug, Deserialize)]
struct Stats {
    additions: Option<Int>,
    deletions: Option<Int>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Commit {
    sha: String,
    commit: CommitText,
    stats: Option<Stats>,
}

impl Commit {
    pub(crate) fn listed(&self) -> Value {
        let date = |person: &Option<Person>| person.as_ref().and_then(|it| it.date.clone());
        let date = date(&self.commit.committer).or_else(|| date(&self.commit.author));
        let mut listed = json!({
            "oid": self.sha,
            "messageHeadline": self.commit.message.split('\n').next().unwrap_or_default(),
            "committedDate": date.as_deref().unwrap_or(UNKNOWN_TIME),
        });
        if let Some(stats) = &self.stats {
            for (key, number) in [("additions", stats.additions), ("deletions", stats.deletions)] {
                if let Some(number) = number {
                    listed[key] = json!(number.0);
                }
            }
        }
        listed
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct File {
    filename: String,
    status: Option<String>,
    pub patch: Option<String>,
    previous_filename: Option<String>,
    changes: Option<Int>,
}

impl File {
    /// Its section of a unified patch.
    fn section(&self) -> String {
        let old = there(self.previous_filename.as_ref()).unwrap_or(&self.filename);
        let status = self.status.as_deref();
        let (added, removed) = (
            status == Some("added"),
            matches!(status, Some("removed" | "deleted")),
        );
        let before = quoted(&format!("a/{old}"));
        let after = quoted(&format!("b/{}", self.filename));
        let patch = there(self.patch.as_ref());
        let mut lines = vec![format!("diff --git {before} {after}")];
        if added {
            lines.push("new file mode 100644".to_owned());
        } else if removed {
            lines.push("deleted file mode 100644".to_owned());
        }
        if old != self.filename {
            let changed = patch.is_some() || count(self.changes) > 0;
            let action = match status {
                Some("copied") => "copy",
                _ => "rename",
            };
            lines.push(format!(
                "similarity index {}%",
                if changed { 0 } else { 100 }
            ));
            lines.push(format!("{action} from {}", quoted(old)));
            lines.push(format!("{action} to {}", quoted(&self.filename)));
        }
        if let Some(patch) = patch {
            let none = || "/dev/null".to_owned();
            lines.push(format!("--- {}", if added { none() } else { before }));
            lines.push(format!("+++ {}", if removed { none() } else { after }));
            lines.push(patch.strip_suffix('\n').unwrap_or(patch).to_owned());
        }
        lines.join("\n") + "\n"
    }
}

/// `originFilesPatch`
pub(crate) fn patch_of(files: &[File]) -> String {
    files.iter().map(File::section).collect()
}

#[derive(Debug, Deserialize)]
struct Output {
    title: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckRun {
    name: String,
    status: Option<String>,
    conclusion: Option<String>,
    details_url: Option<String>,
    output: Option<Output>,
}

impl CheckRun {
    pub(crate) fn shown(&self) -> Value {
        let status = match (self.status.as_deref(), self.conclusion.as_deref()) {
            (Some("completed"), conclusion) => match conclusion {
                Some("success") => "success",
                Some("skipped") => "skipped",
                Some("neutral" | "stale") => "neutral",
                Some("cancelled") => "cancelled",
                Some("action_required") => "action-required",
                _ => "failure",
            },
            (Some("failing"), _) => "failure",
            _ => "pending",
        };
        json!({
            "name": self.name,
            "status": status,
            "description": self.output.as_ref().and_then(|output| output.title.as_ref()),
            "url": self.details_url,
        })
    }
}

/// `checksState`
pub(crate) fn rollup(checks: &[Value]) -> Option<&'static str> {
    let any = |wanted: &[&str]| {
        let mut statuses = checks.iter().filter_map(|check| check["status"].as_str());
        statuses.any(|status| wanted.contains(&status))
    };
    if checks.is_empty() {
        None
    } else if any(&["failure", "cancelled", "action-required"]) {
        Some("failing")
    } else if any(&["pending"]) {
        Some("pending")
    } else {
        Some("passing")
    }
}

#[derive(Debug, Deserialize)]
struct Blocker {
    kind: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Mergeability {
    verdict: Option<String>,
    head_sha: Option<String>,
    blockers: Option<Vec<Blocker>>,
}

impl Mergeability {
    /// What it says of `head`; one pushed since is of other commits.
    pub(crate) fn of(&self, head: &str) -> &'static str {
        if there(self.head_sha.as_ref()).is_some_and(|sha| sha != head) {
            return "unknown";
        }
        let mut blockers = self.blockers.iter().flatten();
        if blockers.any(|blocker| blocker.kind.as_deref() == Some("merge_conflict")) {
            return "conflicting";
        }
        match self.verdict.as_deref() {
            Some("mergeable") => "mergeable",
            _ => "unknown",
        }
    }
}

#[derive(Debug, Deserialize)]
struct GitObject {
    sha: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct GitRef {
    object: Option<GitObject>,
}

impl GitRef {
    pub(crate) fn sha(self) -> Option<String> {
        self.object?.sha
    }
}

/// What a page's token is named by in a cursor, which has no room for it
/// (`pageTokenKey`, over `Hash.string` of upstream's library).
pub(crate) fn token_key(token: &str) -> String {
    let units: Vec<u16> = token.encode_utf16().collect();
    let hash = units.iter().rev().fold(5381_u32, |hash, unit| {
        hash.wrapping_mul(33) ^ u32::from(*unit)
    });
    let mut left = (hash & 0xbfff_ffff) | ((hash >> 1) & 0x4000_0000);
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit(left % 36, 36).unwrap_or('0'));
        left /= 36;
        if left == 0 {
            break;
        }
    }
    let hash: String = digits.iter().rev().collect();
    format!("{hash}-{}", units.len())
}

#[cfg(test)]
mod tests {
    use super::{Pull, token_key};

    #[test]
    fn numbers_may_be_text() {
        let raw = r#"{"number":"42","title":"t","head":{"ref":"h"},"base":{"ref":"b"},
            "webUrl":"https://cursor.com/codebase/a/b/pull/42","additions":"3"}"#;
        let pull: Pull = serde_json::from_str(raw).unwrap();
        assert_eq!((pull.number(), pull.state()), (42, "open"));
        assert!(serde_json::from_str::<Pull>(&raw.replace("\"42\"", "\"x\"")).is_err());
    }

    #[test]
    fn a_token_is_named_by_its_length() {
        assert!(token_key("page-2").ends_with("-6"));
    }
}
