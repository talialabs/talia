//! The checks a base branch requires, for the watch: GitHub lists a check only
//! once its job exists, so every listed check of a head can have passed while a
//! required one has not begun. Upstream does not ask for them.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::activity::next_cursor;
use crate::detail::{CHECK_PAGES, nodes, trimmed};
use crate::list::{Listing, Repository, lock};
use crate::summary::ReadFailure;

/// How long a branch's names are taken to stand.
const HELD_MS: i64 = 10 * 60_000;
/// How long after a failed read they are asked for again.
const RETRY_MS: i64 = 60_000;
const BRANCHES: usize = 512;
const RULE_PAGES: usize = 10;

/// The names a branch requires, by login, repository and branch.
#[derive(Default)]
pub(crate) struct Required(Mutex<HashMap<String, Held>>);

#[derive(Clone)]
struct Held {
    until: i64,
    /// `None` when they were never read.
    names: Option<Vec<String>>,
}

/// The names the head's checks and statuses go by, or `None` when they were not
/// all read.
fn reported(pr: &Value) -> Option<HashSet<&str>> {
    let rollup = &pr["commits"]["nodes"][0]["commit"]["statusCheckRollup"];
    if rollup.is_null() {
        return Some(HashSet::new());
    }
    let listed = rollup["contexts"]["nodes"].as_array()?;
    if listed.len() >= CHECK_PAGES * 100 {
        return None;
    }
    let names = listed
        .iter()
        .filter_map(|check| trimmed(&check["name"]).or_else(|| trimmed(&check["context"])));
    Some(names.collect())
}

impl Listing {
    /// The checks the branch a pull request merges into requires and its head
    /// does not list, going by their names. `found` is what the detail read.
    /// `None` when the branch has such a rule and its names could not be read.
    /// Empty too where a login never sees the head's checks one by one: there
    /// waiting would tell nothing more.
    pub(crate) async fn missing_required(
        &self,
        repository: &Repository,
        found: &Value,
    ) -> Option<Vec<String>> {
        let pr = &found["pullRequest"];
        let Some(reported) = reported(pr) else {
            return Some(Vec::new());
        };
        let base = pr["baseRefName"].as_str().unwrap_or_default();
        // A stack merges into the branch under all of it, whose rules hold.
        let branch = pr["stack"]["baseRefName"].as_str().unwrap_or(base);
        // The detail's own read says whether there can be anything to ask for.
        let rules = found["mergeRules"]["rules"].as_array();
        let ruled = branch != base
            || !pr["baseRef"]["refUpdateRule"].is_null()
            || rules
                .into_iter()
                .flatten()
                .any(|rule| rule["type"] == "REQUIRED_STATUS_CHECKS");
        if !ruled {
            return Some(Vec::new());
        }
        let mut required = self.required_checks(repository, branch).await?;
        required.retain(|name| !reported.contains(name.as_str()));
        Some(required)
    }

    async fn required_checks(&self, repository: &Repository, branch: &str) -> Option<Vec<String>> {
        let scope = self
            .github
            .credential_scope(&repository.host, &repository.name)
            .await;
        let key = format!(
            "{scope} {} {} {branch}",
            repository.host,
            repository.name.to_lowercase()
        );
        let now = self.clock.now_millis();
        let held = lock(&self.required.0).get(&key).cloned();
        if let Some(held) = &held
            && now < held.until
        {
            return held.names.clone();
        }
        let (until, names) = match self.read_required(repository, branch).await {
            Ok(names) => (now + HELD_MS, Some(names)),
            Err(error) => {
                tracing::debug!(
                    why = %error.why(),
                    "the required checks of a branch could not be read"
                );
                // What was read before still says more than nothing.
                (now + RETRY_MS, held.and_then(|held| held.names))
            }
        };
        let mut all = lock(&self.required.0);
        if all.len() >= BRANCHES {
            all.clear();
        }
        let kept = Held {
            until,
            names: names.clone(),
        };
        all.insert(key, kept);
        names
    }

    /// What rulesets and the older branch protection require of a branch.
    async fn read_required(
        &self,
        repository: &Repository,
        branch: &str,
    ) -> Result<Vec<String>, ReadFailure> {
        let Some((owner, name)) = repository.name.split_once('/') else {
            return Ok(Vec::new());
        };
        let mut names = Vec::new();
        let mut after = Value::Null;
        for _ in 0..RULE_PAGES {
            let variables = json!({
                "owner": owner,
                "name": name,
                "ref": format!("refs/heads/{branch}"),
                "after": after,
            });
            let data = self
                .detail_page(
                    repository,
                    "PullRequestRequiredChecks",
                    include_str!("github/queries/required_checks.graphql").trim_end(),
                    variables,
                    false,
                )
                .await?;
            let found = &data["repository"]["ref"];
            let classic = found["refUpdateRule"]["requiredStatusCheckContexts"].as_array();
            let classic = classic.into_iter().flatten().filter_map(trimmed);
            names.extend(classic.map(str::to_owned));
            let ruled = nodes(&found["rules"]).flat_map(|rule| {
                let checks = rule["parameters"]["requiredStatusChecks"].as_array();
                checks.into_iter().flatten()
            });
            let ruled = ruled.filter_map(|check| trimmed(&check["context"]));
            names.extend(ruled.map(str::to_owned));
            let Some(next) = next_cursor(&found["rules"]) else {
                break;
            };
            after = next.into();
        }
        names.sort();
        names.dedup();
        Ok(names)
    }
}
