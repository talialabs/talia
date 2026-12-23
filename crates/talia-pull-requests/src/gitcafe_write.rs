//! What is written on a `GitCafe` pull request: a comment, an answer to a
//! thread and whether a thread is resolved (`GitCafePullRequestProvider`).

use serde_json::{Value, json};

use crate::act::Refused;
use crate::gitcafe::{GitCafe, pull_path};
use crate::gitcafe_json as said;
use crate::gitcafe_page::unavailable;
use crate::hosted::{ApiError, HostReason};
use crate::list::{Listing, Repository};
use crate::origin::UNCLEAR;

/// The actions on a pull request this server does.
pub(crate) const ACTIONS: [&str; 0] = [];

pub(crate) fn capabilities() -> Value {
    json!({
        "diff": true,
        "comment": true,
        "actions": ACTIONS,
        "mergeMethods": [],
        "search": true,
        "stacks": true,
        "reactions": false,
        "mentions": false,
        "referenceSigils": [],
        "review": { "inlineComment": false, "reply": true, "resolve": true, "verdicts": [] },
        "reviewers": { "request": false, "listCandidates": false, "searchCandidates": false },
        "edit": { "changeRequest": false, "comment": false },
    })
}

/// Whether a write that failed so may have been made: the host broke down, or
/// no answer it can be told by came.
pub(crate) fn unclear(error: &ApiError) -> bool {
    match error.status {
        Some(status) => status >= 500,
        None => error.reason == HostReason::Failed,
    }
}

struct Written<'a> {
    api: &'a GitCafe,
    repository: &'a Repository,
    number: u64,
    operation: &'a str,
    /// The API's path of the pull request.
    path: String,
}

/// A thread's id as it goes into a path.
fn thread_of(input: &Value) -> Result<&str, ApiError> {
    let id = input["threadId"].as_str().unwrap_or_default();
    let slug = !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    match slug {
        true => Ok(id),
        false => Err(ApiError::failed("GitCafe thread ids are opaque slugs.")),
    }
}

impl Written<'_> {
    fn failed(&self, error: &ApiError) -> Refused {
        Refused(unavailable(error, self.operation))
    }

    /// Asked before each write, so that nothing is written about a pull
    /// request that cannot be read.
    /// What it says this person may do is kept to: `may` names what is about
    /// to be done, and `refusal` is upstream's sentence for one who may not.
    async fn read(&self, may: &str, refusal: &str) -> Result<(), Refused> {
        let (host, name) = (&self.repository.host, &self.repository.name);
        let pull = self.api.pull(host, name, self.number).await;
        let pull = pull.map_err(|error| self.failed(&error))?;
        if said::viewer_permissions(&pull)[may] == true {
            return Ok(());
        }
        Err(self.failed(&ApiError::failed(refusal)))
    }

    /// One change of the pull request, at `below` it.
    async fn post(&self, below: &str, body: &Value) -> Result<(), Refused> {
        let path = format!("{}{below}", self.path);
        let host = &self.repository.host;
        let sent = self.api.send(host, "POST", &path, Some(body)).await;
        sent.map(drop).map_err(|mut error| {
            if unclear(&error) {
                error.detail = format!("{} {UNCLEAR}", error.detail);
            }
            self.failed(&error)
        })
    }

    async fn comment(&self, input: &Value) -> Result<(), Refused> {
        let refusal = "You need write access on this repository to comment on a change request.";
        self.read("comment", refusal).await?;
        self.post("/comments/", &json!({ "body": input["body"] }))
            .await
    }

    async fn reply(&self, input: &Value) -> Result<(), Refused> {
        let thread = thread_of(input).map_err(|error| self.failed(&error))?;
        let refusal = "You need write access on this repository to reply to a review conversation.";
        self.read("comment", refusal).await?;
        let below = format!("/comments/{thread}/replies");
        self.post(&below, &json!({ "body": input["body"] })).await
    }

    async fn resolve(&self, input: &Value) -> Result<(), Refused> {
        let thread = thread_of(input).map_err(|error| self.failed(&error))?;
        let refusal = "You need write access on this repository, or to have opened this change \
                       request, to resolve a review conversation.";
        self.read("resolve", refusal).await?;
        let path = format!("{}/comments", self.path);
        let comments = self.api.pages(&self.repository.host, &path).await;
        let (comments, _) = comments.map_err(|error| self.failed(&error))?;
        // A reply names its thread's root, so it is not taken for one.
        let root = comments
            .iter()
            .find(|comment| comment["id"] == thread && comment["threadId"] == thread);
        let Some((root, version)) = root.zip(root.and_then(|root| root["version"].as_u64())) else {
            let error = ApiError::failed("GitCafe did not return the thread root.");
            return Err(self.failed(&error));
        };
        let resolved = input["resolved"] == true;
        if !root["resolvedAt"].is_null() == resolved {
            return Ok(());
        }
        let action = if resolved { "resolve" } else { "unresolve" };
        let below = format!("/comments/{thread}/{action}");
        self.post(&below, &json!({ "expectedVersion": version }))
            .await
    }
}

impl Listing {
    /// A write of upstream's `pullRequests.*` on a `GitCafe` pull request.
    pub(crate) async fn gitcafe_act(
        &self,
        method: &str,
        api: &GitCafe,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        let number = input["number"].as_u64().unwrap_or_default();
        let path = pull_path(&repository.name, number);
        let path = path.map_err(|error| unavailable(&error, method))?;
        let written = Written {
            api,
            repository,
            number,
            operation: method,
            path,
        };
        let done = match method {
            "comment" => written.comment(input).await,
            "replyToThread" => written.reply(input).await,
            "setThreadResolution" => written.resolve(input).await,
            "setReaction" => Err(Refused::say(method, "This host has no reactions.")),
            "setLabels" => Err(Refused::say(
                method,
                "This host cannot change the labels on a change request.",
            )),
            _ => Err(Refused::say(method, "This action is not supported.")),
        };
        done.map_err(|refused| refused.0)
    }
}
