//! `pullRequests.listStats`: the line counts of rows already listed, asked of
//! GitHub or GitLab apart from the listing because they cost the most of all
//! on it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use serde_json::{Map, Value, json};

use crate::answers::About;
use crate::github::{GraphQlRequest, Problem};
use crate::gitlab::Glab;
use crate::gitlab_page::STATS_QUERY;
use crate::list::{Listing, Repository, lock};

const HELD_MS: i64 = 60_000;
const HELD: usize = 2_048;
/// How many pull requests one query names.
const PER_REQUEST: usize = 25;
/// And how many merge requests one query to a GitLab names.
const PER_GITLAB_REQUEST: usize = 100;

/// One pull request to ask its host about, and the projects that show it.
struct Wanted {
    name: String,
    number: u64,
    projects: Vec<Repository>,
}

fn text<'a>(input: &'a Value, key: &str) -> &'a str {
    talia_prims::js::trim(input[key].as_str().unwrap_or_default())
}

fn key(reference: &Value) -> String {
    format!(
        "{} {} {} {}",
        text(reference, "projectId"),
        text(reference, "host").to_lowercase(),
        text(reference, "repository").to_lowercase(),
        reference["number"],
    )
}

impl Listing {
    pub async fn list_stats(&self, input: &Value) -> Result<Value, Value> {
        let refs = input["refs"].as_array().map_or(&[][..], Vec::as_slice);
        let now = self.clock.now_millis();
        let mut stats = Vec::new();
        let mut projects: BTreeMap<&str, Vec<Repository>> = BTreeMap::new();
        let mut gitlabs: BTreeSet<String> = BTreeSet::new();
        for reference in refs {
            let project = text(reference, "projectId");
            if !projects.contains_key(project) {
                let of_project = json!({ "projectId": project });
                let (mut supported, _) = self.repositories(&of_project).await?;
                // Counts are held for the account that read them.
                for repository in &mut supported {
                    repository.login = self.read_as(repository).await;
                }
                if let Some(glab) = &self.glab {
                    for (kind, mut repository) in self.found(&of_project).await? {
                        if kind != "gitlab" {
                            continue;
                        }
                        let login = self.gitlab_viewer(glab, &repository).await;
                        repository.login = login.unwrap_or_default();
                        gitlabs.insert(repository.host.clone());
                        supported.push(repository);
                    }
                }
                projects.insert(project, supported);
            }
        }
        let own = |reference: &Value| {
            let repository = text(reference, "repository");
            let host = text(reference, "host").to_lowercase();
            let supported = projects.get(text(reference, "projectId"))?;
            supported.iter().find(|own| {
                own.name.eq_ignore_ascii_case(repository) && (host.is_empty() || own.host == host)
            })
        };
        // Upstream asks in the order of the references' names.
        let mut missing = BTreeMap::new();
        {
            let held = lock(&self.counts);
            for reference in refs {
                let Some(own) = own(reference) else {
                    continue;
                };
                let key = format!("{} {}", key(reference), own.login);
                match held.get(&key) {
                    Some((at, stat, _)) if now - at < HELD_MS => stats.push(stat.clone()),
                    _ => {
                        missing.insert(key, (reference, own));
                    }
                }
            }
        }
        if missing.is_empty() {
            return Ok(json!({ "stats": stats }));
        }

        // By account: a host may be read with a login for each repository.
        let mut accounts: Vec<((String, String), Vec<Wanted>)> = Vec::new();
        for &(reference, own) in missing.values() {
            let number = reference["number"].as_u64().unwrap_or_default();
            // A GitLab has one login a host.
            let login = match gitlabs.contains(&own.host) {
                true => String::new(),
                false => own.login.clone(),
            };
            let account = (own.host.clone(), login);
            let at = match accounts.iter().position(|(held, _)| *held == account) {
                Some(at) => at,
                None => {
                    accounts.push((account, Vec::new()));
                    accounts.len() - 1
                }
            };
            let wanted = &mut accounts[at].1;
            match wanted
                .iter_mut()
                .find(|row| row.number == number && row.name.eq_ignore_ascii_case(&own.name))
            {
                Some(row) if row.projects.iter().any(|p| p.project_id == own.project_id) => {}
                Some(row) => row.projects.push(own.clone()),
                None => wanted.push(Wanted {
                    name: own.name.clone(),
                    number,
                    projects: vec![own.clone()],
                }),
            }
        }

        let mut found = Vec::new();
        for ((host, _), wanted) in &accounts {
            // An account that cannot be read leaves its rows without counts.
            let counted = match &self.glab {
                Some(glab) if gitlabs.contains(host) => self.gitlab_counted(glab, wanted).await,
                _ => self.counted(wanted).await,
            };
            found.extend(counted.unwrap_or_default());
        }
        {
            let mut held = lock(&self.counts);
            for (key, (reference, own)) in &missing {
                let of_reference = |stat: &&Value| {
                    stat["projectId"] == reference["projectId"]
                        && stat["number"] == reference["number"]
                        && text(stat, "repository")
                            .eq_ignore_ascii_case(text(reference, "repository"))
                        && (text(reference, "host").is_empty()
                            || text(stat, "host").eq_ignore_ascii_case(text(reference, "host")))
                };
                if let Some(stat) = found.iter().find(of_reference) {
                    if held.len() >= HELD {
                        held.clear();
                    }
                    let number = reference["number"].as_u64().unwrap_or_default();
                    let about = About::of(own, number);
                    // Each reference's own project, not the repository's.
                    held.insert(key.clone(), (now, stat.clone(), about));
                }
            }
        }
        stats.extend(found);
        Ok(json!({ "stats": stats }))
    }

    /// The counts of one GitLab's rows, asked a project at a time
    /// (`listMergeRequestStats`). One that cannot be read leaves them all out.
    async fn gitlab_counted(&self, glab: &Glab, wanted: &[Wanted]) -> Option<Vec<Value>> {
        let mut named: Vec<&str> = Vec::new();
        for row in wanted {
            if !named.contains(&row.name.as_str()) {
                named.push(&row.name);
            }
        }
        let mut stats = Vec::new();
        for name in named {
            let of: Vec<&Wanted> = wanted.iter().filter(|row| row.name == name).collect();
            for some in of.chunks(PER_GITLAB_REQUEST) {
                let first = some.first()?.projects.first()?;
                let iids: Vec<String> = some.iter().map(|row| row.number.to_string()).collect();
                let variables = json!({ "fullPath": name, "iids": iids });
                let answer = glab
                    .graphql(&first.root, &first.host, STATS_QUERY, variables)
                    .await
                    .ok()?;
                let project = answer.get("data")?.get("project")?;
                let nodes = project["mergeRequests"]["nodes"].as_array();
                let nodes = nodes.map_or(&[][..], Vec::as_slice);
                // In the order they were asked for, not the host's.
                for row in some {
                    let number = row.number.to_string();
                    let node = nodes.iter().find(|node| node["iid"] == number.as_str());
                    let Some(lines) = node
                        .map(|node| &node["diffStatsSummary"])
                        .filter(|lines| !lines.is_null())
                    else {
                        continue;
                    };
                    stats.extend(row.projects.iter().map(|project| {
                        json!({
                            "projectId": project.project_id,
                            "host": project.host,
                            "repository": project.name,
                            "number": row.number,
                            "additions": lines["additions"],
                            "deletions": lines["deletions"],
                        })
                    }));
                }
            }
        }
        Some(stats)
    }

    /// The counts of rows that are read as one login, or nothing when it could
    /// not ask.
    async fn counted(&self, wanted: &[Wanted]) -> Option<Vec<Value>> {
        let mut stats = Vec::new();
        for some in wanted.chunks(PER_REQUEST) {
            let (query, variables) = query(some)?;
            let request = GraphQlRequest {
                query,
                operation_name: "PullRequestStats".to_owned(),
                variables,
                max_bytes: None,
                timeout: None,
            };
            let first = some.first()?.projects.first()?;
            let context = first.context("listPullRequestStats").interactive(true);
            let answer = self.github.graphql(&context, request).await.ok()?;
            // A pull request that is gone leaves only its own row out.
            if !answer.problems.iter().all(gone) {
                return None;
            }
            for (at, row) in some.iter().enumerate() {
                let pull = &answer.data[format!("_{at}_repository")]["pullRequest"];
                if pull.is_null() {
                    continue;
                }
                stats.extend(row.projects.iter().map(|project| {
                    json!({
                        "projectId": project.project_id,
                        "host": project.host,
                        "repository": project.name,
                        "number": row.number,
                        "additions": pull["additions"],
                        "deletions": pull["deletions"],
                    })
                }));
            }
        }
        Some(stats)
    }
}

/// Whether the problem says one aliased pull request, or its repository, is
/// not there.
fn gone(problem: &Problem) -> bool {
    let path = problem.path.as_deref().unwrap_or_default();
    let aliased = path
        .first()
        .and_then(Value::as_str)
        .is_some_and(|alias| alias.starts_with('_') && alias.ends_with("_repository"));
    problem.kind.as_deref() == Some("NOT_FOUND")
        && aliased
        && (path.len() == 1 || (path.len() == 2 && path[1] == "pullRequest"))
}

/// One query for several pull requests, each under an alias, as upstream's
/// GraphQL client writes it.
fn query(wanted: &[Wanted]) -> Option<(String, Value)> {
    let mut declared = String::new();
    let mut fields = String::new();
    let mut variables = Map::new();
    for (at, row) in wanted.iter().enumerate() {
        let (owner, name) = row.name.split_once('/')?;
        let _ = write!(
            declared,
            "$_{at}_owner:String!$_{at}_name:String!$_{at}_number:Int!"
        );
        let _ = write!(
            fields,
            "_{at}_repository:repository(owner:$_{at}_owner name:$_{at}_name){{pullRequest(number:$_{at}_number){{additions deletions}}}}"
        );
        variables.insert(format!("_{at}_owner"), json!(owner));
        variables.insert(format!("_{at}_name"), json!(name));
        variables.insert(format!("_{at}_number"), json!(row.number));
    }
    let query = format!("query PullRequestStats({declared}){{rateLimit{{cost}} {fields}}}");
    Some((query, Value::Object(variables)))
}
