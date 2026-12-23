//! What changes an Azure DevOps pull request: `runAction`, `update` and
//! `requestReviewers`, each a `az repos pr` command
//! (`runPullRequestAction`, `updatePullRequest` and `setPullRequestReviewers`
//! of `AzureDevOpsPullRequestCli`), and the refusals of what Azure DevOps has
//! none of here.

use serde_json::Value;
use talia_prims::js::trim;

use crate::act::{Refused, is_head_sha, moved};
use crate::azure::{AS_JSON, AzError, MAX_BYTES, option, words};
use crate::azure_page::{AzurePages, unavailable};
use crate::list::{Listing, Repository};

pub(crate) const ACTIONS: [&str; 7] = [
    "merge",
    "ready",
    "draft",
    "close",
    "reopen",
    "enable-auto-merge",
    "disable-auto-merge",
];

/// Azure DevOps has no rebase strategy.
pub(crate) const MERGE_METHODS: [&str; 2] = ["merge", "squash"];

const BAD_REVIEWER: &str = "A reviewer is named by an email address or an identity id.";

/// The arguments of `az repos pr update` for `action`.
fn action_args(action: &str, method: Option<&str>) -> Vec<String> {
    let squash = if method == Some("squash") {
        "true"
    } else {
        "false"
    };
    match action {
        "merge" => words(["--status", "completed", "--squash", squash]),
        "enable-auto-merge" => {
            let mut args = words(["--auto-complete", "true"]);
            if method.is_some() {
                args.extend(words(["--squash", squash]));
            }
            args
        }
        "disable-auto-merge" => words(["--auto-complete", "false"]),
        "ready" => words(["--draft", "false"]),
        "draft" => words(["--draft", "true"]),
        "close" => words(["--status", "abandoned"]),
        "reopen" => words(["--status", "active"]),
        _ => Vec::new(),
    }
}

/// What the pages do not offer, refused before anything is run.
fn unoffered(method: &str, input: &Value) -> Option<String> {
    let said = match method {
        "comment" => "This host cannot post a comment on a change request.",
        "updateComment" => "This host cannot rewrite a comment.",
        "replyToThread" => "This host cannot reply to a review conversation.",
        "setThreadResolution" => "This host cannot resolve a review conversation.",
        "setReaction" => "This host has no reactions.",
        "setLabels" | "labelCandidates" => {
            "This host cannot change the labels on a change request."
        }
        "reviewerCandidates" => "This host cannot say who may review a change request.",
        "submitReview" => {
            let verdict = match input["verdict"].as_str() {
                Some("approve") => "approve",
                Some("request-changes") => "request changes on",
                _ => "review",
            };
            return Some(format!("This host cannot {verdict} a change request."));
        }
        _ => return None,
    };
    Some(said.to_owned())
}

/// Why `runAction` cannot be asked of Azure DevOps at all.
fn unsupported(action: &str, input: &Value) -> Option<String> {
    if action == "delete-branch" {
        return Some("This host cannot delete a change request's source branch.".to_owned());
    }
    if !input["stackNumber"].is_null() {
        return Some(
            "This stack action is not supported or has no expected head revision.".to_owned(),
        );
    }
    if !ACTIONS.contains(&action) {
        return Some(format!("This host cannot {action} a change request."));
    }
    if let Some(method) = input["mergeMethod"].as_str()
        && !MERGE_METHODS.contains(&method)
    {
        return Some(format!(
            "This host cannot merge with the {method} strategy."
        ));
    }
    let update = input["updateMethod"].as_str()?;
    Some(format!("This host cannot update a branch by {update}."))
}

impl Listing {
    /// A write of upstream's `pullRequests.*` on Azure DevOps.
    pub(crate) async fn azure_act(
        &self,
        pages: &AzurePages,
        method: &str,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        let say = |detail: &str| Refused::say(method, detail).0;
        if let Some(refused) = unoffered(method, input) {
            return Err(say(&refused));
        }
        match method {
            "runAction" => self.azure_run(pages, repository, input).await,
            "update" => self.azure_rewrite(pages, repository, input).await,
            "requestReviewers" => self.azure_ask(pages, repository, input).await,
            _ => Err(say("This action is not supported.")),
        }
    }

    async fn azure_run(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        const OPERATION: &str = "runAction";
        let say = |detail: String| Refused::say(OPERATION, detail).0;
        let failed = |error| unavailable(error, OPERATION);
        let action = input["action"].as_str().unwrap_or_default();
        if let Some(refused) = unsupported(action, input) {
            return Err(say(refused));
        }
        let number = input["number"].as_u64().unwrap_or_default();
        // Azure DevOps cannot pin a write to a commit, so a head that has
        // moved is refused here.
        if let Some(expected) = input["expectedHeadSha"].as_str() {
            let head = azure_head(pages, &repository.root, number).await;
            let head = head.map_err(failed)?;
            if !head
                .as_deref()
                .is_some_and(|head| is_head_sha(head, trim(expected)))
            {
                return Err(say(moved(head.as_deref(), trim(expected))));
            }
        }
        let args = action_args(action, input["mergeMethod"].as_str());
        let done = update(pages, &repository.root, number, args, None).await;
        done.map_err(failed)
    }

    async fn azure_rewrite(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        const OPERATION: &str = "update";
        let say = |detail: &str| Refused::say(OPERATION, detail).0;
        if !input["maintainerCanModify"].is_null() {
            return Err(say("This host does not support maintainer edits."));
        }
        let title = input["title"].as_str().map(trim);
        let body = input["body"].as_str();
        let fields: Vec<(String, Option<String>)> = [
            title.map(|title| option("--title", title)),
            body.map(|body| option("--description", body)),
        ]
        .into_iter()
        .flatten()
        .collect();
        if fields.is_empty() {
            return Err(say("Nothing was changed."));
        }
        // `az` has one stdin, so each value read from it needs its own call.
        let apart = fields.iter().filter(|(_, stdin)| stdin.is_some()).count() > 1;
        let width = if apart { 1 } else { fields.len() };
        let number = input["number"].as_u64().unwrap_or_default();
        for batch in fields.chunks(width) {
            let stdin = batch.iter().find_map(|(_, stdin)| stdin.clone());
            let args = batch.iter().map(|(arg, _)| arg.clone()).collect();
            let done = update(pages, &repository.root, number, args, stdin).await;
            done.map_err(|error| unavailable(error, OPERATION))?;
        }
        Ok(())
    }

    async fn azure_ask(
        &self,
        pages: &AzurePages,
        repository: &Repository,
        input: &Value,
    ) -> Result<(), Value> {
        const OPERATION: &str = "requestReviewers";
        let asked = input["reviewers"].as_array();
        let names: Vec<&str> = asked
            .into_iter()
            .flatten()
            .filter_map(|reviewer| reviewer["id"].as_str().map(trim))
            .collect();
        // `-x` is an option to `az`, and `@path` has it read a file, which
        // upstream lets through.
        let refused = |name: &&str| name.is_empty() || name.starts_with(['-', '@']);
        if names.is_empty() || names.iter().any(refused) {
            return Err(Refused::say(OPERATION, BAD_REVIEWER).0);
        }
        let number = input["number"].as_u64().unwrap_or_default().to_string();
        let verb = if input["requested"] == true {
            "add"
        } else {
            "remove"
        };
        let mut args = words(["repos", "pr", "reviewer", verb, "--detect", "true", "--id"]);
        args.push(number);
        // Repeating `--reviewers` replaces the earlier list.
        args.push("--reviewers".to_owned());
        args.extend(names.into_iter().map(str::to_owned));
        args.extend(AS_JSON.map(str::to_owned));
        let cwd = &repository.root;
        let done = pages.az.run(cwd, None, args, None, MAX_BYTES).await;
        done.map(drop)
            .map_err(|error| unavailable(error, OPERATION))
    }
}

/// The source commit of the latest push to the pull request.
async fn azure_head(pages: &AzurePages, cwd: &str, number: u64) -> Result<Option<String>, AzError> {
    let pull = pages.pull(cwd, number).await?;
    let Some(location) = pull.location.as_ref() else {
        return Ok(None);
    };
    let iterations = pages.az.iterations(cwd, location, number).await;
    let latest = iterations.unwrap_or_default().pop();
    Ok(latest.map(|latest| latest.head))
}

async fn update(
    pages: &AzurePages,
    cwd: &str,
    number: u64,
    fields: Vec<String>,
    stdin: Option<String>,
) -> Result<(), AzError> {
    let mut args = words(["repos", "pr", "update", "--detect", "true", "--id"]);
    args.push(number.to_string());
    args.extend(fields);
    args.extend(AS_JSON.map(str::to_owned));
    pages
        .az
        .run(cwd, None, args, stdin.as_deref(), MAX_BYTES)
        .await?;
    Ok(())
}
