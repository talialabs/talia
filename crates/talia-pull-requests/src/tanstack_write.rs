//! The writes of the pages on a TanStack Source pull request: what is said on
//! it, and what is done with it. Each change is sent once, whatever answers it.

use futures_util::future::join;
use futures_util::stream::{self, StreamExt};
use serde_json::{Map, Value, json};

use crate::act::{Refused, access_refusal, is_head_sha, moved};
use crate::hosted::{Api, HostReason};
use crate::list::{Listing, Repository};
use crate::remote::encode_component;
use crate::tanstack::{Client, unavailable, unclear};
use crate::tanstack_json::{Label, Pull, State};

/// What TanStack Source can be told to do with a pull request.
pub(crate) const ACTIONS: [&str; 9] = [
    "merge",
    "ready",
    "draft",
    "close",
    "reopen",
    "update-branch",
    "enable-auto-merge",
    "disable-auto-merge",
    "revert",
];
const MERGE_METHODS: [&str; 2] = ["merge", "squash"];
const UPDATE_METHODS: [&str; 2] = ["merge", "rebase"];
const VERDICTS: [&str; 3] = ["approve", "request-changes", "comment"];
const LABEL_REFUSAL: &str = "You need triage access on this repository to change its labels.";
const REVIEWER_REFUSAL: &str = "You need write access on this repository to ask for a review.";

/// What the pages offer for a TanStack Source pull request.
pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": MERGE_METHODS,
        "updateMethods": UPDATE_METHODS,
        "search": true,
        "stacks": true,
        // A merge lands every layer below it on its own.
        "stackActions": false,
        "reactions": false,
        "labels": true,
        "review": {
            "inlineComment": true,
            "rangeComment": true,
            "reply": true,
            "resolve": true,
            "verdicts": VERDICTS,
        },
        // It lists nobody to pick from: a review is asked for by username.
        "reviewers": { "request": true, "listCandidates": false },
        "edit": { "changeRequest": true, "comment": true },
    })
}

/// What `viewer` may do. `may_merge` is what the base branch's rules say,
/// which only the pages ask.
pub(crate) fn viewer_permissions(pull: &Pull, viewer: Option<&str>, may_merge: bool) -> Value {
    let row = &pull.row;
    let open = row.state == State::Open;
    let authored = viewer.is_some_and(|viewer| {
        let author = row.author.as_deref().map(talia_prims::js::to_lower_case);
        author == Some(talia_prims::js::to_lower_case(viewer))
    });
    let mut actions = Vec::new();
    if open {
        actions.push(if row.draft { "ready" } else { "draft" });
        actions.push("close");
        if !row.draft && may_merge {
            actions.push("merge");
        }
        actions.push("update-branch");
        actions.push(match pull.auto_merge {
            None => "enable-auto-merge",
            Some(_) => "disable-auto-merge",
        });
    } else if row.state == State::Closed {
        actions.push("reopen");
    }
    // An author's approval and request for changes are refused, as on GitHub.
    let verdicts: &[&str] = if authored { &["comment"] } else { &VERDICTS };
    let update_methods: &[&str] = if open { &UPDATE_METHODS } else { &[] };
    json!({
        "actions": actions,
        "comment": pull.locked != Some(true),
        "resolve": true,
        "verdicts": verdicts,
        "requestReviewers": open,
        "labels": true,
        "editChangeRequest": true,
        "updateMethods": update_methods,
    })
}

/// An id that goes into an address or a body.
fn numbered(id: &Value) -> Option<u64> {
    let id = id.as_str()?;
    let digits = !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| id.parse().ok())?
}

fn listed(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn blank(text: &str) -> bool {
    talia_prims::js::trim(text).is_empty()
}

/// Where a remark of a review goes: the side and line of the diff
/// (`toReviewComment`). A range over both sides goes to its last line. One
/// that runs backwards on one side is refused, which upstream shortens too:
/// the refusal says where it is.
fn line_comment(draft: &Value, commit: &str) -> Result<Value, String> {
    let line = |position: &Value| {
        let (side, field) = match position["kind"].as_str() {
            Some("added") => ("new", "newLine"),
            Some("deleted") => ("old", "oldLine"),
            _ if position["side"] == "left" => ("old", "oldLine"),
            _ => ("new", "newLine"),
        };
        (side, position[field].as_u64().unwrap_or_default())
    };
    let (side, end) = line(&draft["position"]);
    let start = draft.get("startPosition").filter(|start| !start.is_null());
    let mut comment = Map::new();
    comment.insert("path".to_owned(), draft["path"].clone());
    comment.insert("side".to_owned(), json!(side));
    comment.insert("line".to_owned(), json!(end));
    if let Some((from, start)) = start.map(line)
        && from == side
    {
        if start > end {
            return Err(format!(
                "TanStack Source holds a comment on several lines only when they run down one \
                 side of the diff, and the one on {} from line {start} to line {end} ({side} \
                 side) does not. Nothing was sent.",
                draft["path"].as_str().unwrap_or_default(),
            ));
        }
        if start < end {
            comment.insert("startLine".to_owned(), json!(start));
        }
    }
    comment.insert("commitId".to_owned(), json!(commit));
    comment.insert("body".to_owned(), draft["body"].clone());
    Ok(Value::Object(comment))
}

/// The pull request a write is for.
struct Written<'a> {
    listing: &'a Listing,
    api: &'a Api,
    client: Client<'a>,
    number: u64,
    operation: &'a str,
}

impl Written<'_> {
    fn refuse<T>(&self, detail: impl Into<String>) -> Result<T, Refused> {
        Err(Refused::say(self.operation, detail))
    }

    async fn send(
        &self,
        method: &'static str,
        path: String,
        body: Option<Value>,
    ) -> Result<(), Refused> {
        let sent = self.client.send(method, &path, body.as_ref()).await;
        sent.map_err(|mut error| {
            if let Some(said) = unclear(&error) {
                said.clone_into(&mut error.detail);
            }
            Refused(unavailable(&error, self.operation))
        })
    }

    fn base(&self) -> Result<String, Refused> {
        let base = self.client.base();
        base.map_err(|error| Refused(unavailable(&error, self.operation)))
    }

    fn pull_path(&self) -> Result<String, Refused> {
        Ok(format!("{}/pulls/{}", self.base()?, self.number))
    }

    /// The pull request and who asks, read before each write that depends on
    /// them: it can be locked, pushed to or closed while its page is open.
    async fn read(&self) -> Result<(Pull, String), Refused> {
        let host = self.client.host;
        let (pull, viewer) = join(
            self.client.pull(self.number),
            self.listing.tanstack_viewer(self.api, host),
        )
        .await;
        let failed = |error| Refused(unavailable(&error, self.operation));
        Ok((pull.map_err(failed)?, viewer.map_err(failed)?))
    }

    /// The head, unless it is no longer the one the caller read.
    fn pinned<'p>(&self, input: &Value, pull: &'p Pull) -> Result<Option<&'p str>, Refused> {
        let head = pull.head_sha.as_deref();
        match input["expectedHeadSha"].as_str() {
            Some(expected) if !head.is_some_and(|head| is_head_sha(head, expected)) => {
                self.refuse(moved(head, expected))
            }
            _ => Ok(head),
        }
    }

    async fn comment(&self, input: &Value) -> Result<(), Refused> {
        let (pull, _) = self.read().await?;
        if pull.locked == Some(true) {
            return self.refuse(
                "You need write access on this repository to comment on a change request.",
            );
        }
        let path = format!("{}/issues/{}/comments", self.base()?, self.number);
        self.send("POST", path, Some(json!({ "body": input["body"] })))
            .await
    }

    async fn reply(&self, input: &Value) -> Result<(), Refused> {
        let (pull, _) = self.read().await?;
        if pull.locked == Some(true) {
            return self.refuse(
                "You need write access on this repository to reply to a review conversation.",
            );
        }
        let Some(thread) = numbered(&input["threadId"]) else {
            return self.refuse("TanStack Source thread ids are numbers.");
        };
        let path = format!("{}/comments", self.pull_path()?);
        let said = json!({ "replyTo": thread, "body": input["body"] });
        self.send("POST", path, Some(said)).await
    }

    async fn resolve(&self, input: &Value) -> Result<(), Refused> {
        self.read().await?;
        let Some(thread) = numbered(&input["threadId"]) else {
            return self.refuse("TanStack Source thread ids are numbers.");
        };
        let path = format!("{}/threads/{thread}", self.pull_path()?);
        let resolved = json!({ "resolved": input["resolved"] == true });
        self.send("PUT", path, Some(resolved)).await
    }

    async fn review(&self, input: &Value) -> Result<(), Refused> {
        let verdict = input["verdict"].as_str().unwrap_or_default();
        let body = input["body"].as_str().unwrap_or_default();
        let comments = listed(&input["comments"]);
        let (said, access) = match verdict {
            "approve" => ("approved", "approve"),
            "request-changes" => ("changes_requested", "request changes on"),
            "comment" => ("commented", "review"),
            _ => return self.refuse(format!("This host cannot {verdict} a change request.")),
        };
        if verdict != "approve" && blank(body) && comments.is_empty() {
            return self.refuse("A review needs a summary or at least one comment.");
        }
        let (pull, viewer) = self.read().await?;
        let authored = pull.row.author.as_deref().is_some_and(|author| {
            talia_prims::js::to_lower_case(author) == talia_prims::js::to_lower_case(&viewer)
        });
        if authored && verdict != "comment" {
            return self.refuse(format!(
                "You need write access on this repository to {access} a change request."
            ));
        }
        if !comments.is_empty() && pull.locked == Some(true) {
            return self.refuse(
                "You need write access on this repository to comment on a line of a change request.",
            );
        }
        let head = self.pinned(input, &pull)?;
        let mut review = json!({ "verdict": said });
        if !body.is_empty() {
            review["body"] = json!(body);
        }
        if !comments.is_empty() {
            let Some(head) = head else {
                return self.refuse(
                    "TanStack Source has not reported the pull request's head, which line \
                     comments pin to.",
                );
            };
            let lines = comments.iter().map(|draft| line_comment(draft, head));
            let lines = lines.collect::<Result<Vec<_>, _>>();
            let lines = lines.map_err(|why| Refused::say(self.operation, why))?;
            review["comments"] = lines.into();
        }
        let path = format!("{}/reviews", self.pull_path()?);
        self.send("POST", path, Some(review)).await
    }

    async fn run(&self, input: &Value) -> Result<(), Refused> {
        let action = input["action"].as_str().unwrap_or_default();
        if action == "delete-branch" {
            return self.refuse("This host cannot delete a change request's source branch.");
        }
        if !input["stackNumber"].is_null() {
            return self
                .refuse("This stack action is not supported or has no expected head revision.");
        }
        if !ACTIONS.contains(&action) {
            return self.refuse(format!("This host cannot {action} a change request."));
        }
        let method = input["mergeMethod"].as_str();
        if let Some(method) = method.filter(|method| !MERGE_METHODS.contains(method)) {
            return self.refuse(format!(
                "This host cannot merge with the {method} strategy."
            ));
        }
        let update = input["updateMethod"].as_str();
        if let Some(method) = update.filter(|method| !UPDATE_METHODS.contains(method)) {
            return self.refuse(format!("This host cannot update a branch by {method}."));
        }
        let (pull, viewer) = self.read().await?;
        let permissions = viewer_permissions(&pull, Some(&viewer), true);
        if !listed(&permissions["actions"]).iter().any(|a| a == action) {
            return self.refuse(access_refusal(action));
        }
        if update.is_some() && listed(&permissions["updateMethods"]).is_empty() {
            return self.refuse(access_refusal("update-branch"));
        }
        let head = self.pinned(input, &pull)?;
        let path = self.pull_path()?;
        let squash = if method == Some("squash") {
            "squash"
        } else {
            "merge"
        };
        match action {
            "merge" => {
                let Some(head) = head else {
                    return self
                        .refuse("TanStack Source has not reported the pull request's head yet.");
                };
                let merge = json!({ "merge_method": squash, "sha": head });
                self.send("PUT", format!("{path}/merge"), Some(merge)).await
            }
            "ready" => self.send("PUT", format!("{path}/ready"), None).await,
            "draft" => self.send("DELETE", format!("{path}/ready"), None).await,
            "close" | "reopen" => {
                let state = if action == "close" { "closed" } else { "open" };
                self.send("PATCH", path, Some(json!({ "state": state })))
                    .await
            }
            "update-branch" => {
                let mut body = json!({ "rebase": update == Some("rebase") });
                if let Some(head) = head {
                    body["sha"] = json!(head);
                }
                self.send("POST", format!("{path}/update-branch"), Some(body))
                    .await
            }
            "enable-auto-merge" => {
                let how = json!({ "merge_method": squash });
                self.send("PUT", format!("{path}/auto-merge"), Some(how))
                    .await
            }
            "disable-auto-merge" => {
                self.send("DELETE", format!("{path}/auto-merge"), None)
                    .await
            }
            _ => self.refuse(access_refusal(action)),
        }
    }

    /// An author may edit without the host saying so, so nothing is asked.
    async fn rewrite(&self, input: &Value) -> Result<(), Refused> {
        if !input["maintainerCanModify"].is_null() {
            return self.refuse("This host does not support maintainer edits.");
        }
        let mut changed = Map::new();
        for field in ["title", "body"] {
            if let Some(value) = input.get(field).filter(|value| value.is_string()) {
                changed.insert(field.to_owned(), value.clone());
            }
        }
        if changed.is_empty() {
            return self.refuse("Nothing was changed.");
        }
        let path = self.pull_path()?;
        self.send("PATCH", path, Some(Value::Object(changed))).await
    }

    async fn edit_comment(&self, input: &Value) -> Result<(), Refused> {
        let Some(id) = numbered(&input["commentId"]) else {
            return self.refuse("TanStack Source comment ids are numbers.");
        };
        let path = format!("{}/issues/comments/{id}", self.base()?);
        self.send("PATCH", path, Some(json!({ "body": input["body"] })))
            .await
    }

    async fn ask_review(&self, input: &Value) -> Result<(), Refused> {
        let (pull, _) = self.read().await?;
        if pull.row.state != State::Open {
            return self.refuse(REVIEWER_REFUSAL);
        }
        let named = listed(&input["reviewers"]).iter();
        let named: Vec<&Value> = named.map(|reviewer| &reviewer["id"]).collect();
        let change = match input["requested"] == true {
            true => json!({ "add": named }),
            false => json!({ "remove": named }),
        };
        let path = format!("{}/reviewers", self.pull_path()?);
        self.send("POST", path, Some(change)).await
    }

    async fn label(&self, input: &Value) -> Result<(), Refused> {
        self.read().await?;
        let path = format!("{}/issues/{}/labels", self.base()?, self.number);
        if input["applied"] == true {
            let added = json!({ "labels": input["labels"] });
            return self.send("POST", path, Some(added)).await;
        }
        let names = listed(&input["labels"]).iter().filter_map(Value::as_str);
        let names: Vec<&str> = names.collect();
        // A dot segment would take the address to the pull request itself.
        if names.iter().any(|name| matches!(*name, "" | "." | "..")) {
            return self.refuse(LABEL_REFUSAL);
        }
        let taken = names.iter().map(|name| {
            let path = format!("{path}/{}", encode_component(name));
            async move {
                let sent = self.client.send("DELETE", &path, None).await;
                (*name, sent)
            }
        });
        let taken: Vec<_> = taken.collect();
        let taken: Vec<_> = stream::iter(taken).buffered(2).collect().await;
        let (mut stayed, mut why) = (Vec::new(), None);
        for (name, sent) in taken {
            match sent {
                Ok(()) => {}
                // The pull request was just read: the label is already off.
                Err(error) if error.reason == HostReason::NotFound => {}
                Err(error) => {
                    stayed.push(name);
                    why.get_or_insert(error);
                }
            }
        }
        let Some(mut error) = why else {
            return Ok(());
        };
        if let Some(said) = unclear(&error) {
            said.clone_into(&mut error.detail);
        }
        if stayed.len() < names.len() {
            let stayed = stayed.join(", ");
            error.detail = format!("{} Not confirmed taken off: {stayed}.", error.detail);
        }
        Err(Refused(unavailable(&error, self.operation)))
    }
}

impl Listing {
    pub(crate) async fn tanstack_act(
        &self,
        method: &str,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        let written = Written {
            listing: self,
            api,
            client: Client {
                api,
                host: &repository.host,
                repository: &repository.name,
            },
            number: input["number"].as_u64().unwrap_or_default(),
            operation: method,
        };
        let done = match method {
            "runAction" => written.run(input).await,
            "comment" => written.comment(input).await,
            "submitReview" => written.review(input).await,
            "update" => written.rewrite(input).await,
            "updateComment" => written.edit_comment(input).await,
            "replyToThread" => written.reply(input).await,
            "setThreadResolution" => written.resolve(input).await,
            "requestReviewers" => written.ask_review(input).await,
            "setLabels" => written.label(input).await,
            "setReaction" => written.refuse("This host has no reactions."),
            _ => written.refuse("This action is not supported."),
        };
        done.map_err(|refused| refused.0)
    }

    /// The repository's labels, with those the pull request wears.
    pub(crate) async fn tanstack_label_choices(
        &self,
        api: &Api,
        repository: &Repository,
        input: &Value,
    ) -> Result<Value, Value> {
        let client = Client {
            api,
            host: &repository.host,
            repository: &repository.name,
        };
        let number = input["number"].as_u64().unwrap_or_default();
        let failed = |error| unavailable(&error, "labelCandidates");
        let base = client.base().map_err(failed)?;
        let path = format!("{base}/labels");
        let (labels, pull) = join(client.read::<Vec<Label>>(&path), client.pull(number)).await;
        let (labels, pull) = (labels.map_err(failed)?, pull.map_err(failed)?);
        let candidates: Vec<Value> = labels
            .into_iter()
            .map(|label| {
                json!({
                    "name": label.name,
                    "color": label.color,
                    "description": label.description,
                    "isApplied": pull.row.labels.contains(&label.name),
                })
            })
            .collect();
        Ok(json!({ "candidates": candidates, "truncated": false }))
    }
}
