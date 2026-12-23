//! `pullRequests.activity` on GitHub: the conversation of a pull request
//! (`getPullRequestActivity` and `listReviewThreadComments` of
//! `GitHubPullRequestApi`, put together as the provider does).

use std::collections::{HashMap, HashSet};

use futures_util::future::join;
use serde_json::{Map, Value, json};

use crate::answers::About;
use crate::bitbucket::waited_for;
use crate::detail::{limited, nodes, trimmed};
use crate::github::{Context, GitHubError, GraphQlRequest};
use crate::list::{Listing, Repository};
use crate::summary::{ReadFailure, Reason};

/// The documents this read sends, one a line.
const DOCUMENTS: &str = include_str!("github/queries/activity.graphql");
const PAGES: usize = 10;
const TTL_MS: i64 = 60_000;
/// How many requested reviewers are asked for with the threads.
const REVIEWERS: u32 = 50;

struct Target<'a> {
    repository: &'a Repository,
    owner: &'a str,
    name: &'a str,
    number: u64,
}

/// The issue comments and reviews, and who wrote the change.
#[derive(Default)]
struct Remarks {
    author: Value,
    commits: Vec<Value>,
    comments: Vec<Value>,
    stats: HashMap<String, Value>,
    truncated: bool,
    /// Where a next read would start, when the comments or reviews go on.
    next: Option<[Value; 2]>,
    /// The host's time of the first answer.
    read_at: Option<i64>,
}

/// Where the reading of the comments and reviews begins.
enum From {
    Start {
        commits: bool,
    },
    /// After these comments and reviews; a `null` one was read to its end.
    Cursors([Value; 2]),
}

/// The review threads and what else the same read carries.
#[derive(Default)]
struct Threads {
    threads: Vec<Value>,
    comment_count: u64,
    truncated: bool,
    more_threads: bool,
    dismissals: HashMap<String, String>,
    reactions: Vec<Value>,
    reactions_by_id: HashMap<String, Vec<Value>>,
    edited_by_id: HashMap<String, String>,
    reviewers: Vec<Value>,
    avatars: HashMap<String, String>,
    bots: HashSet<String>,
    commits: Vec<Value>,
    /// `None` when the threads could not be read.
    review_requests: Option<Vec<Value>>,
}

impl Listing {
    /// Upstream's `pullRequests.activity`, or its error.
    pub async fn activity(&self, input: &Value) -> Result<Value, Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            let key = format!("activity {input}");
            if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let activity = self.gitlab_activity(glab, &repository, input).await?;
            self.hold_read(key, about, mark, activity.clone());
            return Ok(activity);
        }
        if let Some((gt, repository)) = self.on_forgejo(input).await {
            let key = format!("activity {input}");
            if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let activity = self.forgejo_activity(gt, &repository, input).await?;
            self.hold_read(key, about, mark, activity.clone());
            return Ok(activity);
        }
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            let key = format!("activity {input}");
            if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let read = self.bitbucket_activity(api, &repository, input);
            let activity = waited_for(read).await?;
            self.hold_read(key, about, mark, activity.clone());
            return Ok(activity);
        }
        if let Some((pages, repository)) = self.on_azure(input).await {
            let key = format!("activity {input}");
            if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let activity = self.azure_activity(pages, &repository, input).await?;
            self.hold_read(key, about, mark, activity.clone());
            return Ok(activity);
        }
        if let Some((pages, repository)) = self.on_origin(input).await {
            let key = format!("activity {input}");
            if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let read = self.origin_activity(pages, &repository, input);
            let activity = waited_for(read).await?;
            self.hold_read(key, about, mark, activity.clone());
            return Ok(activity);
        }
        if let Some((api, repository)) = self.on_gitcafe(input).await {
            let key = format!("activity {input}");
            if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let activity = self.gitcafe_activity(api, &repository, input).await?;
            self.hold_read(key, about, mark, activity.clone());
            return Ok(activity);
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let key = format!("activity {input}");
            if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, number);
            let mark = self.mark(&about);
            let activity = self.tanstack_activity(api, &repository, input).await?;
            self.hold_read(key, about, mark, activity.clone());
            return Ok(activity);
        }
        let repository = self.addressed(input).await?;
        let key = format!("activity {} {input}", repository.login);
        if let Some(held) = self.held(&key, TTL_MS, TTL_MS) {
            return Ok(held);
        }
        let about = About::of(&repository, number);
        let mark = self.mark(&about);
        let activity = self.read_activity(&repository, number).await;
        let activity = activity.map_err(|failure| {
            let mut wire = failure.wire();
            if wire["_tag"] == "PullRequestOperationError" {
                wire["operation"] = json!("activity");
            }
            wire
        })?;
        self.hold_read(key, about, mark, activity.clone());
        Ok(activity)
    }

    /// A pull request's `state` and `checks` read alone, for the watch of a
    /// host that sends no change events: GitLab, Forgejo, Bitbucket, Azure
    /// DevOps and Cursor Origin.
    pub async fn watch_checks(&self, input: &Value) -> Result<Value, ReadFailure> {
        let number = input["number"].as_u64().unwrap_or_default();
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            return self.gitlab_checks(glab, &repository, number).await;
        }
        let checks = if let Some((gt, repository)) = self.on_forgejo(input).await {
            self.forgejo_checks(gt, &repository, number).await
        } else if let Some((api, repository)) = self.on_bitbucket(input).await {
            self.bitbucket_checks(api, &repository, number).await
        } else if let Some((pages, repository)) = self.on_azure(input).await {
            self.azure_checks(pages, &repository, number).await
        } else if let Some((api, repository)) = self.on_tanstack(input).await {
            self.tanstack_checks(api, &repository, number).await
        } else if let Some((pages, repository)) = self.on_origin(input).await {
            self.origin_checks(pages, &repository, number).await
        } else {
            return Err(ReadFailure {
                reason: Reason::Failed,
                detail: "This host's checks are not read alone.".to_owned(),
                operation: "checks",
            });
        };
        checks.map_err(|error| ReadFailure::of_wire(&error))
    }

    /// The conversation as the host has it now, for the watch: from its start,
    /// or from where an earlier read stopped (that read's `nextRemarks`). No
    /// commits, which the watch does not look at.
    pub(crate) async fn watch_conversation(
        &self,
        input: &Value,
        after: Option<&Value>,
    ) -> Result<Value, ReadFailure> {
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            let activity = self.gitlab_activity(glab, &repository, input).await;
            return activity.map_err(|error| ReadFailure::of_wire(&error));
        }
        if let Some((gt, repository)) = self.on_forgejo(input).await {
            let activity = self.forgejo_activity(gt, &repository, input).await;
            return activity.map_err(|error| ReadFailure::of_wire(&error));
        }
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            let activity = self.bitbucket_activity(api, &repository, input).await;
            return activity.map_err(|error| ReadFailure::of_wire(&error));
        }
        if let Some((pages, repository)) = self.on_azure(input).await {
            let activity = self.azure_activity(pages, &repository, input).await;
            return activity.map_err(|error| ReadFailure::of_wire(&error));
        }
        if let Some((api, repository)) = self.on_gitcafe(input).await {
            let activity = self.gitcafe_activity(api, &repository, input).await;
            return activity.map_err(|error| ReadFailure::of_wire(&error));
        }
        if let Some((api, repository)) = self.on_tanstack(input).await {
            let activity = self.tanstack_activity(api, &repository, input).await;
            return activity.map_err(|error| ReadFailure::of_wire(&error));
        }
        if let Some((pages, repository)) = self.on_origin(input).await {
            let activity = self.origin_activity(pages, &repository, input).await;
            return activity.map_err(|error| ReadFailure::of_wire(&error));
        }
        let repository = self.addressed(input).await;
        let repository = repository.map_err(|error| ReadFailure::of_wire(&error))?;
        let target = Self::target(&repository, input["number"].as_u64().unwrap_or_default())?;
        let from = match after {
            None => From::Start { commits: false },
            Some(after) => From::Cursors([
                after["commentsAfter"].clone(),
                after["reviewsAfter"].clone(),
            ]),
        };
        let (remarks, threads) = match after {
            None => {
                let (remarks, threads) =
                    join(self.remarks(&target, from), self.shown_threads(&target)).await;
                (remarks.map_err(ReadFailure::from)?, threads?)
            }
            // The review threads and why reviews were dismissed are the first
            // read's.
            Some(after) => {
                let dismissals = serde_json::from_value(after["dismissals"].clone());
                let threads = Threads {
                    dismissals: dismissals.unwrap_or_default(),
                    ..Threads::default()
                };
                let remarks = self.remarks(&target, from).await;
                (remarks.map_err(ReadFailure::from)?, threads)
            }
        };
        let read_at = remarks.read_at;
        let next = remarks.next.clone().map(|[comments, reviews]| {
            json!({
                "commentsAfter": comments,
                "reviewsAfter": reviews,
                "dismissals": threads.dismissals,
            })
        });
        let mut page = combine(&repository.host, remarks, threads);
        if let Some(at) = read_at {
            page["remarksReadAt"] = json!(at);
        }
        if let Some(next) = next {
            page["nextRemarks"] = next;
        }
        Ok(page)
    }

    fn target<'a>(repository: &'a Repository, number: u64) -> Result<Target<'a>, ReadFailure> {
        let Some((owner, name)) = repository.name.split_once('/') else {
            return Err(ReadFailure {
                reason: Reason::Failed,
                detail: "The repository name is not valid.".to_owned(),
                operation: "activity",
            });
        };
        Ok(Target {
            repository,
            owner,
            name,
            number,
        })
    }

    /// The review threads, or that they could not be read.
    async fn shown_threads(&self, target: &Target<'_>) -> Result<Threads, ReadFailure> {
        match self.threads(target).await {
            Ok(threads) => Ok(threads),
            Err(error) if limited(&error) => Err(ReadFailure::from(error)),
            // The conversation is still shown without its threads.
            Err(_) => Ok(Threads {
                truncated: true,
                more_threads: true,
                ..Threads::default()
            }),
        }
    }

    async fn read_activity(
        &self,
        repository: &Repository,
        number: u64,
    ) -> Result<Value, ReadFailure> {
        let target = Self::target(repository, number)?;
        let from = From::Start { commits: true };
        let (remarks, threads) =
            join(self.remarks(&target, from), self.shown_threads(&target)).await;
        let threads = threads?;
        Ok(combine(
            &repository.host,
            remarks.map_err(ReadFailure::from)?,
            threads,
        ))
    }

    /// Upstream's `pullRequests.threadComments`: the next comments of one
    /// review thread, or its error.
    pub async fn thread_comments(&self, input: &Value) -> Result<Value, Value> {
        const OPERATION: &str = "getReviewThreadComments";
        self.origin_lacks("threadComments", input).await?;
        let repository = self.addressed(input).await?;
        let told = |detail: &str| {
            json!({
                "_tag": "PullRequestOperationError",
                "operation": "threadComments",
                "detail": detail,
            })
        };
        let Some((owner, name)) = repository.name.split_once('/') else {
            return Err(told("The repository name is not valid."));
        };
        let request = GraphQlRequest {
            query: include_str!("github/queries/thread_comments.graphql").to_owned(),
            operation_name: "ReviewThreadComments".to_owned(),
            variables: json!({
                "owner": owner,
                "name": name,
                "number": input["number"],
                "threadId": input["threadId"],
                "after": input["cursor"],
            }),
            max_bytes: None,
            timeout: None,
        };
        let context = Context::new(&repository.host, OPERATION);
        let answer = self.github.graphql(&context, request).await;
        let data = answer
            .and_then(crate::github::GraphQlAnswer::strict)
            .map_err(|error| {
                let mut wire = ReadFailure::from(error).wire();
                if wire["_tag"] == "PullRequestOperationError" {
                    wire["operation"] = json!("threadComments");
                }
                wire
            })?;
        let thread = &data["node"];
        let asked = &data["repository"]["pullRequest"]["id"];
        // The thread id is the client's, so it has to be of this pull request.
        if asked.is_null() || *asked != thread["pullRequest"]["id"] {
            return Err(told(
                "The named subject did not belong to the named pull request.",
            ));
        }
        let viewer = trimmed(&data["viewer"]["login"]);
        let loaded: Vec<&Value> = nodes(&thread["comments"]).collect();
        let comments: Vec<Value> = loaded
            .iter()
            .filter(|comment| comment["isMinimized"] != true)
            .map(|comment| thread_comment(comment, viewer))
            .collect();
        let hidden = loaded.len() - comments.len();
        Ok(json!({
            "comments": comments,
            "nextCursor": next_cursor(&thread["comments"]),
            "hiddenCount": hidden,
        }))
    }

    /// One query of this read, whose answer may have no errors.
    async fn page(
        &self,
        target: &Target<'_>,
        operation: &str,
        name: &str,
        variables: Value,
    ) -> Result<Value, GitHubError> {
        let answer = self.dated_page(target, operation, name, variables).await;
        answer.map(|(data, _)| data)
    }

    /// [`page`](Self::page) with the host's time of the answer.
    async fn dated_page(
        &self,
        target: &Target<'_>,
        operation: &str,
        name: &str,
        variables: Value,
    ) -> Result<(Value, Option<i64>), GitHubError> {
        let query = DOCUMENTS.lines().find(|line| {
            let after = line.split_once(' ').map_or("", |(_, rest)| rest);
            after
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with('('))
        });
        let request = GraphQlRequest {
            query: query.unwrap_or_default().to_owned(),
            operation_name: name.to_owned(),
            variables,
            max_bytes: None,
            timeout: None,
        };
        let context = Context::new(&target.repository.host, operation).interactive(true);
        let answer = self.github.graphql(&context, request).await?;
        let date = answer.date;
        Ok((answer.strict()?, date))
    }

    /// The `pullRequest` of an answer, which has to be there.
    fn pull_request(
        target: &Target<'_>,
        operation: &str,
        data: &Value,
    ) -> Result<Value, GitHubError> {
        let found = &data["repository"]["pullRequest"];
        if found.is_null() {
            return Err(GitHubError::NotFound {
                host: target.repository.host.clone(),
                operation: operation.to_owned(),
                errors: Vec::new(),
                credential: None,
                account: None,
                repository_visible: false,
            });
        }
        Ok(found.clone())
    }

    async fn remarks(&self, target: &Target<'_>, from: From) -> Result<Remarks, GitHubError> {
        const OPERATION: &str = "getPullRequestActivity";
        let mut remarks = Remarks::default();
        let (mut after, mut wanted, commits) = match from {
            From::Start { commits } => ([Value::Null, Value::Null], [true, true], commits),
            From::Cursors(after) => {
                let wanted = [!after[0].is_null(), !after[1].is_null()];
                (after, wanted, false)
            }
        };
        let mut unstated = Vec::new();
        for page in 0..PAGES {
            if wanted == [false, false] {
                break;
            }
            let variables = json!({
                "owner": target.owner,
                "name": target.name,
                "number": target.number,
                "head": commits && page == 0,
                "withComments": wanted[0],
                "commentsAfter": after[0],
                "withReviews": wanted[1],
                "reviewsAfter": after[1],
            });
            let (data, date) = self
                .dated_page(target, OPERATION, "PullRequestActivity", variables)
                .await?;
            let pr = Self::pull_request(target, OPERATION, &data)?;
            if page == 0 {
                remarks.read_at = date;
            }
            if commits && page == 0 {
                remarks.author = actor(&pr["author"]).unwrap_or_default();
                for node in nodes(&pr["commits"]) {
                    let commit = &node["commit"];
                    if commit["parents"]["totalCount"].as_u64().unwrap_or_default() <= 1 {
                        unstated.push(commit["id"].clone());
                    }
                    remarks.commits.push(json!({
                        "oid": commit["oid"],
                        "messageHeadline": commit["messageHeadline"],
                        "committedDate": commit["committedDate"],
                        "authors": nodes(&commit["authors"])
                            .filter_map(signature)
                            .collect::<Vec<_>>(),
                    }));
                }
            }
            remarks
                .comments
                .extend(nodes(&pr["comments"]).filter_map(issue_comment));
            remarks
                .comments
                .extend(nodes(&pr["reviews"]).filter_map(review));
            for (at, connection) in ["comments", "reviews"].iter().enumerate() {
                let next = next_cursor(&pr[*connection]);
                wanted[at] = wanted[at] && next.is_some();
                after[at] = next.map_or(Value::Null, Value::from);
            }
        }
        remarks.truncated = after != [Value::Null, Value::Null];
        remarks.next = remarks.truncated.then_some(after);
        if !unstated.is_empty() {
            // A commit without its counts is still a commit.
            let ids = json!({ "ids": unstated });
            let stats = self
                .page(target, OPERATION, "PullRequestCommitStats", ids)
                .await;
            let stats = stats.unwrap_or_default();
            for commit in stats["nodes"].as_array().into_iter().flatten() {
                if commit["__typename"] == "Commit"
                    && let Some(oid) = commit["oid"].as_str()
                {
                    remarks.stats.insert(oid.to_owned(), commit.clone());
                }
            }
        }
        Ok(remarks)
    }

    async fn threads(&self, target: &Target<'_>) -> Result<Threads, GitHubError> {
        const OPERATION: &str = "listReviewThreadComments";
        let asked = |reviewers: u32| {
            json!({
                "owner": target.owner,
                "name": target.name,
                "number": target.number,
                "requestedReviewers": reviewers,
                "requestEvents": reviewers > 0,
            })
        };
        let mut data = self
            .page(target, OPERATION, "ReviewThreads", asked(REVIEWERS))
            .await;
        // A credential that may not read the organization still reads the rest.
        if let Err(GitHubError::Response { errors, .. }) = &data
            && !errors.is_empty()
            && errors
                .iter()
                .all(|error| error.contains("requestedReviewer"))
        {
            data = self
                .page(target, OPERATION, "ReviewThreads", asked(0))
                .await;
        }
        let data = data?;
        let pr = Self::pull_request(target, OPERATION, &data)?;
        let viewer = trimmed(&data["viewer"]["login"]);
        let mut threads = Threads::default();
        threads.add_first(&pr, viewer);
        let mut cursor = threads.add_threads(&pr["reviewThreads"], viewer);
        for _ in 1..PAGES {
            let Some(after) = cursor.take() else {
                break;
            };
            let variables = json!({
                "owner": target.owner,
                "name": target.name,
                "number": target.number,
                "after": after,
            });
            let data = self
                .page(target, OPERATION, "ReviewThreadPages", variables)
                .await?;
            let pr = Self::pull_request(target, OPERATION, &data)?;
            let viewer = trimmed(&data["viewer"]["login"]);
            cursor = threads.add_threads(&pr["reviewThreads"], viewer);
        }
        threads.more_threads = cursor.is_some();
        threads.truncated |= threads.more_threads;

        let mut after = next_cursor(&pr["reviewDismissals"]);
        let mut seen = HashSet::new();
        while let Some(cursor) = after.take() {
            if seen.len() == PAGES || !seen.insert(cursor.clone()) {
                break;
            }
            let variables = json!({
                "owner": target.owner,
                "name": target.name,
                "number": target.number,
                "after": cursor,
            });
            let data = self
                .page(target, OPERATION, "ReviewDismissals", variables)
                .await?;
            let pr = Self::pull_request(target, OPERATION, &data)?;
            threads.add_dismissals(&pr["timelineItems"]);
            after = next_cursor(&pr["timelineItems"]);
        }
        Ok(threads)
    }
}

impl Threads {
    /// A page of threads; answers where the next one starts.
    fn add_threads(&mut self, connection: &Value, viewer: Option<&str>) -> Option<String> {
        for thread in nodes(connection) {
            for comment in nodes(&thread["comments"]) {
                self.meet(&comment["author"]);
            }
            let path = thread["path"].as_str().filter(|path| !path.is_empty());
            let loaded: Vec<&Value> = nodes(&thread["comments"]).collect();
            let shown: Vec<&Value> = loaded
                .iter()
                .copied()
                .filter(|comment| comment["isMinimized"] != true)
                .collect();
            let (Some(path), Some(id)) = (path, trimmed(&thread["id"])) else {
                continue;
            };
            if shown.is_empty() {
                continue;
            }
            let total = thread["comments"]["totalCount"]
                .as_u64()
                .unwrap_or_default();
            let count = total.saturating_sub((loaded.len() - shown.len()) as u64);
            let line = thread["line"].as_u64().filter(|line| *line > 0);
            let left = thread["diffSide"]
                .as_str()
                .is_some_and(|side| side.eq_ignore_ascii_case("LEFT"));
            let comments: Vec<Value> = shown
                .iter()
                .map(|comment| thread_comment(comment, viewer))
                .collect();
            let mut shaped = json!({
                "id": id,
                "path": path,
                "line": line,
                "side": if left { "left" } else { "right" },
                "isResolved": thread["isResolved"],
                "isOutdated": thread["isOutdated"],
                "comments": comments,
                "commentCount": count,
            });
            if let Some(next) = next_cursor(&thread["comments"]) {
                shaped["nextCommentsCursor"] = json!(next);
                self.truncated = true;
            }
            // Only the threads' own query asks for the hunk.
            let hunk = nodes(&thread["firstComment"]).next();
            let lines = snippet(hunk.and_then(|comment| comment["diffHunk"].as_str()));
            if !lines.is_empty() {
                shaped["snippet"] = json!(lines);
            }
            self.comment_count += count;
            self.threads.push(shaped);
        }
        next_cursor(connection)
    }

    /// What only the first page carries, about the whole pull request.
    fn add_first(&mut self, pr: &Value, viewer: Option<&str>) {
        let requested: Vec<&Value> = nodes(&pr["reviewRequests"])
            .map(|request| &request["requestedReviewer"])
            .collect();
        // Someone whose review was hidden is not listed as a reviewer.
        let latest: Vec<&Value> = nodes(&pr["latestReviews"])
            .filter(|review| review["isMinimized"] != true)
            .map(|review| &review["author"])
            .collect();
        self.meet(&pr["author"]);
        for node in nodes(&pr["comments"]).chain(nodes(&pr["reviews"])) {
            self.meet(&node["author"]);
        }
        for raw in requested.iter().chain(&latest) {
            self.meet(raw);
        }
        for node in nodes(&pr["reviewRequestEvents"]).filter(|node| node.get("createdAt").is_some())
        {
            self.meet(&node["actor"]);
            self.meet(&node["requestedReviewer"]);
        }
        self.review_requests = Some(review_requests(&pr["reviewRequestEvents"]));
        let mut listed = HashSet::new();
        for raw in requested.into_iter().chain(latest) {
            let Some(reviewer) = actor(raw).or_else(|| team(raw)) else {
                continue;
            };
            if listed.insert(reviewer["login"].clone().to_string()) {
                self.reviewers.push(reviewer);
            }
        }
        for node in nodes(&pr["commits"]) {
            let commit = &node["commit"];
            let (Some(oid), Some(date)) =
                (trimmed(&commit["oid"]), trimmed(&commit["committedDate"]))
            else {
                continue;
            };
            self.commits.push(json!({
                "oid": oid,
                "messageHeadline": commit["messageHeadline"],
                "committedDate": date,
                "authors": nodes(&commit["authors"])
                    .filter_map(linked_author)
                    .collect::<Vec<_>>(),
            }));
            if let (Some(checks), Some(shaped)) = (
                commit_checks(&commit["statusCheckRollup"]),
                self.commits.last_mut(),
            ) {
                shaped["checks"] = checks;
            }
        }
        for node in nodes(&pr["comments"]).chain(nodes(&pr["reviews"])) {
            let Some(id) = trimmed(&node["id"]) else {
                continue;
            };
            if let Some(edited) = trimmed(&node["lastEditedAt"]) {
                self.edited_by_id.insert(id.to_owned(), edited.to_owned());
            }
            let found = reactions(&node["reactionGroups"], viewer);
            if !found.is_empty() {
                self.reactions_by_id.insert(id.to_owned(), found);
            }
        }
        self.reactions = reactions(&pr["reactionGroups"], viewer);
        self.add_dismissals(&pr["reviewDismissals"]);
    }

    /// Where an author's picture is, and whether it is a bot.
    fn meet(&mut self, raw: &Value) {
        let Some(login) = trimmed(&raw["login"]) else {
            return;
        };
        if let Some(avatar) = trimmed(&raw["avatarUrl"]) {
            self.avatars.insert(login.to_owned(), avatar.to_owned());
        }
        if raw["__typename"] == "Bot" {
            self.bots.insert(login.to_owned());
        }
    }

    fn add_dismissals(&mut self, connection: &Value) {
        for node in nodes(connection) {
            let review = trimmed(&node["review"]["id"]);
            if let (Some(review), Some(message)) = (review, trimmed(&node["dismissalMessage"])) {
                self.dismissals
                    .insert(review.to_owned(), message.to_owned());
            }
        }
    }
}

pub(crate) fn next_cursor(connection: &Value) -> Option<String> {
    let page = &connection["pageInfo"];
    if page["hasNextPage"] != true {
        return None;
    }
    trimmed(&page["endCursor"]).map(str::to_owned)
}

pub(crate) fn actor(raw: &Value) -> Option<Value> {
    let login = trimmed(&raw["login"])?;
    let mut actor = json!({
        "login": login,
        "name": trimmed(&raw["name"]),
        "avatarUrl": trimmed(&raw["avatarUrl"]),
    });
    if raw["__typename"] == "Bot" {
        actor["isBot"] = json!(true);
    }
    Some(actor)
}

/// `toReviewRequestEvents`: who was asked for a review and when, oldest
/// first. A request for a deleted team names nobody.
fn review_requests(connection: &Value) -> Vec<Value> {
    let mut requests: Vec<Value> = nodes(connection)
        .filter_map(|node| {
            let at = trimmed(&node["createdAt"])?;
            let asked = &node["requestedReviewer"];
            let reviewer = team(asked).or_else(|| actor(asked))?;
            Some(json!({ "actor": actor(&node["actor"]), "reviewer": reviewer, "createdAt": at }))
        })
        .collect();
    requests.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    requests
}

/// `toCommitChecks`: GitHub's verdict on a commit and how many of its checks
/// passed.
fn commit_checks(rollup: &Value) -> Option<Value> {
    let contexts = &rollup["contexts"];
    let total = contexts["totalCount"].as_u64().filter(|total| *total > 0)?;
    let state = match rollup["state"].as_str()?.to_uppercase().as_str() {
        "SUCCESS" => "passing",
        "FAILURE" | "ERROR" => "failing",
        "PENDING" | "EXPECTED" => "pending",
        _ => return None,
    };
    let counted = |counts: &str, passing: &[&str]| -> u64 {
        let entries = contexts[counts].as_array().into_iter().flatten();
        entries
            .filter(|entry| {
                let state = entry["state"].as_str().unwrap_or_default().to_uppercase();
                passing.contains(&state.as_str())
            })
            .filter_map(|entry| entry["count"].as_u64())
            .sum()
    };
    let passed = counted("checkRunCountsByState", &["SUCCESS", "NEUTRAL", "SKIPPED"])
        + counted("statusContextCountsByState", &["SUCCESS"]);
    Some(json!({ "state": state, "passed": passed.min(total), "total": total }))
}

/// How many hunk lines a thread carries: its own line and the two above it.
const SNIPPET_LINES: usize = 3;

/// `reviewThreadSnippet`: the end of a comment's diff hunk, numbered.
fn snippet(hunk: Option<&str>) -> Vec<Value> {
    let mut lines = hunk.unwrap_or_default().split('\n');
    let Some((mut old, mut new)) = lines.next().and_then(hunk_starts) else {
        return Vec::new();
    };
    let mut numbered = Vec::new();
    let at = |line: u64| (line > 0).then_some(line);
    for raw in lines {
        let (kind, line) = match raw.chars().next() {
            Some('+') => {
                new += 1;
                ("added", at(new - 1))
            }
            Some('-') => {
                old += 1;
                ("deleted", at(old - 1))
            }
            Some(' ') | None => {
                old += 1;
                new += 1;
                ("context", at(new - 1))
            }
            Some(_) => continue,
        };
        let text = raw.get(1..).unwrap_or_default();
        numbered.push(json!({ "kind": kind, "line": line, "text": text }));
    }
    numbered.split_off(numbered.len().saturating_sub(SNIPPET_LINES))
}

/// The first old and new line of `@@ -a[,b] +c[,d] @@`.
fn hunk_starts(header: &str) -> Option<(u64, u64)> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit());
    let range = |text: &str| -> Option<u64> {
        let (start, count) = match text.split_once(',') {
            Some((start, count)) => (start, Some(count)),
            None => (text, None),
        };
        (digits(start) && count.is_none_or(digits)).then_some(())?;
        start.parse().ok()
    };
    let (old, rest) = header.strip_prefix("@@ -")?.split_once(" +")?;
    let (new, _) = rest.split_once(" @@")?;
    Some((range(old)?, range(new)?))
}

/// `org/slug`, which no user's login can be.
fn team(raw: &Value) -> Option<Value> {
    let login = trimmed(&raw["combinedSlug"])?;
    Some(json!({
        "login": login,
        "name": trimmed(&raw["teamName"]),
        "avatarUrl": trimmed(&raw["teamAvatarUrl"]),
    }))
}

/// A commit's author as its signature names them, linked to a login or not.
fn signature(raw: &Value) -> Option<Value> {
    let login = trimmed(&raw["user"]["login"])
        .or_else(|| trimmed(&raw["name"]))
        .or_else(|| trimmed(&raw["email"]))?;
    Some(json!({ "login": login, "name": trimmed(&raw["name"]), "avatarUrl": null }))
}

fn linked_author(raw: &Value) -> Option<Value> {
    let login = trimmed(&raw["user"]["login"]).or_else(|| trimmed(&raw["name"]))?;
    Some(json!({
        "login": login,
        "name": trimmed(&raw["name"]),
        "avatarUrl": trimmed(&raw["avatarUrl"]),
    }))
}

/// A remark as the conversation lists it.
fn remark(raw: &Value, kind: &str, created: &Value, state: Option<&str>) -> Value {
    json!({
        "id": raw["id"],
        "kind": kind,
        "author": actor(&raw["author"]),
        "body": raw["body"].as_str().unwrap_or_default(),
        "createdAt": created,
        "editedAt": raw["lastEditedAt"],
        "url": trimmed(&raw["url"]),
        "path": null,
        "reviewState": state,
    })
}

fn issue_comment(raw: &Value) -> Option<Value> {
    (raw["isMinimized"] != true).then(|| remark(raw, "issue-comment", &raw["createdAt"], None))
}

fn review(raw: &Value) -> Option<Value> {
    let submitted = trimmed(&raw["submittedAt"])?;
    let state = trimmed(&raw["state"]);
    let verdict = state.is_some_and(|state| {
        ["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].contains(&state.to_uppercase().as_str())
    });
    let body = raw["body"].as_str().unwrap_or_default();
    // A review without words or a verdict only holds line comments, read apart.
    if raw["isMinimized"] == true || (talia_prims::js::trim(body).is_empty() && !verdict) {
        return None;
    }
    Some(remark(raw, "review", &json!(submitted), state))
}

fn thread_comment(raw: &Value, viewer: Option<&str>) -> Value {
    let mut comment = json!({
        "id": raw["id"],
        "author": actor(&raw["author"]),
        "body": raw["body"],
        "createdAt": raw["createdAt"],
        "editedAt": raw["lastEditedAt"],
        "url": trimmed(&raw["url"]),
        "reactions": reactions(&raw["reactionGroups"], viewer),
    });
    if let Some(url) = trimmed(&raw["pullRequestReview"]["url"]) {
        comment["reviewUrl"] = json!(url);
    }
    comment
}

/// GitHub's `reactionGroups` as the client reads them. The viewer is counted
/// but not named, since the client says "You".
pub fn reactions(groups: &Value, viewer: Option<&str>) -> Vec<Value> {
    let groups = groups.as_array().into_iter().flatten();
    groups
        .filter_map(|group| {
            let content = match trimmed(&group["content"])?.to_uppercase().as_str() {
                "THUMBS_UP" => "thumbs-up",
                "THUMBS_DOWN" => "thumbs-down",
                "LAUGH" => "laugh",
                "HOORAY" => "hooray",
                "CONFUSED" => "confused",
                "HEART" => "heart",
                "ROCKET" => "rocket",
                "EYES" => "eyes",
                _ => return None,
            };
            let logins: Vec<&str> = nodes(&group["reactors"])
                .filter_map(|reactor| trimmed(&reactor["login"]))
                .collect();
            let total = group["reactors"]["totalCount"].as_u64().unwrap_or_default();
            let count = total.max(logins.len() as u64);
            let others: Vec<&str> = logins
                .into_iter()
                .filter(|login| {
                    viewer.is_none_or(|viewer| login.to_lowercase() != viewer.to_lowercase())
                })
                .collect();
            (count > 0).then(|| {
                json!({
                    "content": content,
                    "count": count,
                    "actors": others,
                    "viewerHasReacted": group["viewerHasReacted"],
                })
            })
        })
        .collect()
}

/// GitHub keeps why a review was dismissed apart from the review, and some
/// bots' reviews hold only HTML comments.
fn without_comments(text: &str) -> String {
    let mut kept = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("<!--") {
        let Some((_, after)) = after.split_once("-->") else {
            break;
        };
        kept.push_str(before);
        rest = after;
    }
    kept.push_str(rest);
    kept
}

/// Gives an author the picture or the bot mark another read of them had.
fn with_avatar(author: &mut Value, threads: &Threads, host: &str) {
    let Some(login) = author["login"].as_str().map(str::to_owned) else {
        return;
    };
    if threads.bots.contains(&login) {
        author["isBot"] = json!(true);
    }
    if !author["avatarUrl"].is_null() {
        return;
    }
    let handle = login.len() <= 39
        && login.starts_with(|c: char| c.is_ascii_alphanumeric())
        && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let avatar = threads
        .avatars
        .get(&login)
        .cloned()
        .or_else(|| handle.then(|| format!("https://{host}/{login}.png?size=80")));
    if let Some(avatar) = avatar {
        author["avatarUrl"] = json!(avatar);
    }
}

fn combine(host: &str, remarks: Remarks, mut threads: Threads) -> Value {
    let comment_count = remarks.comments.len() as u64 + threads.comment_count;
    let mut comments = remarks.comments;
    for thread in &threads.threads {
        for comment in thread["comments"].as_array().into_iter().flatten() {
            let mut said: Map<String, Value> = comment.as_object().cloned().unwrap_or_default();
            said.remove("reviewUrl");
            said.insert("kind".to_owned(), json!("review-comment"));
            said.insert("path".to_owned(), thread["path"].clone());
            said.insert("reviewState".to_owned(), Value::Null);
            comments.push(Value::Object(said));
        }
    }
    for comment in &mut comments {
        let id = comment["id"].as_str().unwrap_or_default().to_owned();
        let dismissed = comment["kind"] == "review"
            && comment["reviewState"]
                .as_str()
                .is_some_and(|state| state.eq_ignore_ascii_case("DISMISSED"))
            && comment["body"]
                .as_str()
                .is_some_and(|body| talia_prims::js::trim(&without_comments(body)).is_empty());
        if dismissed && let Some(reason) = threads.dismissals.get(&id) {
            comment["body"] = json!(reason);
        }
        with_avatar(&mut comment["author"], &threads, host);
        if comment.get("reactions").is_none() {
            let found = threads.reactions_by_id.get(&id);
            comment["reactions"] = json!(found.cloned().unwrap_or_default());
        }
        if let Some(edited) = threads.edited_by_id.get(&id) {
            comment["editedAt"] = json!(edited);
        }
    }
    comments.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));

    let mut commits = match threads.commits.is_empty() {
        true => remarks.commits,
        false => std::mem::take(&mut threads.commits),
    };
    for commit in &mut commits {
        let stats = commit["oid"]
            .as_str()
            .and_then(|oid| remarks.stats.get(oid));
        if let Some(stats) = stats {
            let count = |key: &str| stats[key].as_i64().unwrap_or_default().max(0);
            commit["additions"] = json!(count("additions"));
            commit["deletions"] = json!(count("deletions"));
            if !stats["changedFilesIfAvailable"].is_null() {
                commit["changedFiles"] = json!(count("changedFilesIfAvailable"));
            }
        }
        for author in commit["authors"].as_array_mut().into_iter().flatten() {
            with_avatar(author, &threads, host);
        }
    }

    let mut review_threads = std::mem::take(&mut threads.threads);
    for thread in &mut review_threads {
        for comment in thread["comments"].as_array_mut().into_iter().flatten() {
            with_avatar(&mut comment["author"], &threads, host);
        }
    }
    let mut author = remarks.author;
    with_avatar(&mut author, &threads, host);
    let mut requests = threads.review_requests.take();
    for request in requests.iter_mut().flatten() {
        with_avatar(&mut request["actor"], &threads, host);
        with_avatar(&mut request["reviewer"], &threads, host);
    }
    let mut conversation = json!({
        "author": author,
        "reviewers": threads.reviewers,
        "reactions": threads.reactions,
        "commits": commits,
        "comments": comments,
        "commentCount": comment_count,
        "commentsTruncated": remarks.truncated || threads.truncated,
        "reviewThreadsTruncated": threads.more_threads,
        "reviewThreads": review_threads,
    });
    if let Some(requests) = requests {
        conversation["reviewRequests"] = json!(requests);
    }
    conversation
}
