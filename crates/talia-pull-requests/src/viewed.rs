//! Which files of a pull request its reader has ticked off:
//! `pullRequests.filesViewed` and `setFilesViewed`. GitHub keeps them; for
//! GitLab and Forgejo they are kept here (`viewed_kept`), and for Bitbucket
//! (`viewed_here`).

use std::fmt::Write;

use serde_json::{Map, Value, json};

use crate::act::{Refused, Target};
use crate::answers::About;
use crate::bitbucket::waited_for;
use crate::detail::{nodes, trimmed};
use crate::list::{Listing, Repository, lock};
use crate::viewed_kept::Forge;

const HELD_MS: i64 = 15_000;
const MAX_PAGES: usize = 5;
/// GitHub takes one path a mutation; this many go in one document.
const PER_REQUEST: usize = 100;

fn key(input: &Value) -> String {
    let host = input["host"].as_str().unwrap_or_default();
    format!(
        "viewed {} {} {} {}",
        input["projectId"].as_str().unwrap_or_default(),
        host.to_lowercase(),
        input["repository"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase(),
        input["number"],
    )
}

impl Listing {
    /// The next read of the ticks of one pull request, or of every one, asks
    /// GitHub.
    pub(crate) fn forget_viewed(&self, input: Option<&Value>) {
        // Held while the answers are dropped, so that none is put back.
        let mut written = lock(&self.tick_epoch);
        *written += 1;
        match input {
            Some(input) => {
                // Whichever account they were read as.
                let of = format!("{} ", key(input));
                lock(&self.cache).retain(|key, _| !key.starts_with(&of));
            }
            None => lock(&self.cache).retain(|key, _| !key.starts_with("viewed ")),
        }
    }

    pub async fn files_viewed(&self, input: &Value) -> Result<Value, Value> {
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            return self.bitbucket_files_viewed(api, &repository, input).await;
        }
        if let Some((forge, repository)) = self.keeps_none(input).await {
            let key = format!("{} kept", key(input));
            if let Some(held) = self.held(&key, HELD_MS, HELD_MS) {
                return Ok(held);
            }
            let about = About::of(&repository, input["number"].as_u64().unwrap_or_default());
            let since = *lock(&self.tick_epoch);
            let read = self.kept_viewed(forge, &repository, input).await;
            let answer = read.map_err(|refused| refused.0)?;
            self.hold_ticks(since, key, about, &answer);
            return Ok(answer);
        }
        let repository = self.addressed(input).await?;
        // The ticks are one account's.
        let key = format!("{} {}", key(input), repository.login);
        if let Some(held) = self.held(&key, HELD_MS, HELD_MS) {
            return Ok(held);
        }
        let about = About::of(&repository, input["number"].as_u64().unwrap_or_default());
        let since = *lock(&self.tick_epoch);
        let read = match Target::new("filesViewed", repository, input) {
            Ok(target) => self.read_viewed(&target).await,
            Err(refused) => Err(refused),
        };
        let answer = read.map_err(|refused| refused.0)?;
        self.hold_ticks(since, key, about, &answer);
        Ok(answer)
    }

    /// Holds what a read found, unless ticks were written since it began: it
    /// may not have seen them.
    fn hold_ticks(&self, since: u64, key: String, about: About, answer: &Value) {
        let written = lock(&self.tick_epoch);
        if *written == since {
            self.hold_about(key, about, answer.clone());
        }
    }

    pub async fn set_files_viewed(&self, input: &Value) -> Result<(), Value> {
        if let Some((api, repository)) = self.on_bitbucket(input).await {
            return waited_for(self.bitbucket_set_files_viewed(api, &repository, input)).await;
        }
        if let Some((forge, repository)) = self.keeps_none(input).await {
            let done = self.keep_viewed(forge, &repository, input).await;
            self.forget_viewed(Some(input));
            return done.map_err(|refused| refused.0);
        }
        let repository = self.addressed(input).await?;
        let done = match Target::new("setFilesViewed", repository, input) {
            Ok(target) => self.tick(&target, input).await,
            Err(refused) => Err(refused),
        };
        // Ticking a file says nothing about the pull request: only the ticks
        // are read again, also after a write that got part of the way.
        self.forget_viewed(Some(input));
        done.map_err(|refused| refused.0)
    }

    /// The forge of a pull request whose host keeps no ticks.
    async fn keeps_none(&self, input: &Value) -> Option<(Forge<'_>, Repository)> {
        if let Some((glab, repository)) = self.on_gitlab(input).await {
            return Some((Forge::GitLab(glab), repository));
        }
        let (gt, repository) = self.on_forgejo(input).await?;
        Some((Forge::Forgejo(gt), repository))
    }

    async fn read_viewed(&self, target: &Target<'_>) -> Result<Value, Refused> {
        let mut files = Vec::new();
        let mut after: Option<String> = None;
        let mut truncated = false;
        for page in 1.. {
            let mut variables = Map::new();
            variables.insert("owner".to_owned(), json!(target.owner));
            variables.insert("name".to_owned(), json!(target.name));
            variables.insert("number".to_owned(), json!(target.number));
            if let Some(after) = &after {
                variables.insert("after".to_owned(), json!(after));
            }
            let variables = Value::Object(variables);
            let data = self
                .send(target, "PullRequestFilesViewed", variables)
                .await?;
            let found = &data["repository"]["pullRequest"]["files"];
            let info = &found["pageInfo"];
            let next = trimmed(&info["endCursor"])
                .filter(|_| info["hasNextPage"] == true)
                .map(str::to_owned);
            // A cursor handed back unchanged would page for ever.
            if next.is_some() && next == after {
                truncated = true;
                break;
            }
            files.extend(nodes(found).filter_map(|node| {
                let path = node["path"].as_str().filter(|path| !path.is_empty())?;
                let state = node["viewerViewedState"].as_str().unwrap_or_default();
                let state = talia_prims::js::trim(state).to_uppercase();
                let state = match state.as_str() {
                    "VIEWED" => "viewed",
                    "DISMISSED" => "dismissed",
                    _ => "unviewed",
                };
                Some(json!({ "path": path, "state": state }))
            }));
            after = next;
            if after.is_none() {
                break;
            }
            if page == MAX_PAGES {
                truncated = true;
                break;
            }
        }
        Ok(json!({ "files": files, "truncated": truncated }))
    }

    async fn tick(&self, target: &Target<'_>, input: &Value) -> Result<(), Refused> {
        let files = input["files"].as_array().map_or(&[][..], Vec::as_slice);
        if files.is_empty() {
            return Ok(());
        }
        let id = self.node_id(target).await?;
        for some in files.chunks(PER_REQUEST) {
            let (query, variables) = ticks(&id, some);
            self.send_document(target, "SetFileViewed", query, variables)
                .await?;
        }
        Ok(())
    }
}

/// One mutation for several files, each under an alias, as upstream's GraphQL
/// client writes it. Top-level fields run in order, so the last tick of a path
/// wins.
fn ticks(id: &Value, files: &[Value]) -> (String, Value) {
    let mut declared = String::new();
    let mut fields = String::new();
    let mut variables = Map::new();
    for (at, file) in files.iter().enumerate() {
        let _ = write!(
            declared,
            "$_{at}_pullRequestId:ID!$_{at}_path:String!$_{at}_viewed:Boolean!"
        );
        for (field, rule) in [
            ("markFileAsViewed", "include"),
            ("unmarkFileAsViewed", "skip"),
        ] {
            let _ = write!(
                fields,
                "_{at}_{field}:{field}(input:{{pullRequestId:$_{at}_pullRequestId path:$_{at}_path}})@{rule}(if:$_{at}_viewed){{clientMutationId}}"
            );
        }
        variables.insert(format!("_{at}_pullRequestId"), id.clone());
        variables.insert(format!("_{at}_path"), file["path"].clone());
        variables.insert(format!("_{at}_viewed"), file["viewed"].clone());
    }
    let query = format!("mutation SetFileViewed({declared}){{{fields}}}");
    (query, Value::Object(variables))
}
