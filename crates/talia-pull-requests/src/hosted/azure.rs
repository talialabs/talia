//! Azure DevOps, over `az` and its DevOps extension (`AzureDevOpsCli`).
//! `az` reads an argument that starts with `@` as a file of this machine, so
//! such a value goes over standard input or is refused.

use std::sync::{Arc, LazyLock};

use regex::Regex;
use serde_json::Value;

use super::{Hosted, Unanswered, Urls, text};
use crate::azure::{Az, MAX_BYTES, option, scope_of};

static UUID: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$").ok());

/// `az repos show` of a repository with much to say.
const REPOSITORY_BYTES: usize = 8 * MAX_BYTES;

/// The options that name `repository`, and what goes over standard input.
pub(super) struct Named {
    args: Vec<String>,
    stdin: Option<String>,
}

impl Hosted {
    /// `az … --only-show-errors --output json`, read.
    async fn az_json(
        &self,
        cwd: &str,
        args: Vec<String>,
        stdin: Option<&str>,
    ) -> Result<Value, Unanswered> {
        let az = Az::new(self.env.clone(), self.git.clone(), Arc::clone(&self.clock));
        let printed = az.json(cwd, args, stdin, REPOSITORY_BYTES).await;
        let printed = printed.map_err(|_| Unanswered::default())?;
        serde_json::from_str(&printed).map_err(|_| Unanswered::default())
    }

    /// `repositoryOptions`: `project/name`, or the repository's URL, as options.
    async fn azure_named(
        &self,
        cwd: &str,
        repository: &str,
        name_option: &str,
    ) -> Result<Named, Unanswered> {
        if let Some(scope) = scope_of(talia_prims::js::trim(repository)) {
            return Ok(Named {
                args: vec![
                    format!("{name_option}={}", scope.repository),
                    format!("--project={}", scope.project),
                    "--organization".to_owned(),
                    scope.organization,
                ],
                stdin: None,
            });
        }
        let parts: Vec<&str> = repository
            .split('/')
            .map(talia_prims::js::trim)
            .filter(|part| !part.is_empty())
            .collect();
        let name = parts.last().copied();
        let name = name.unwrap_or_else(|| talia_prims::js::trim(repository));
        let (name, name_stdin) = option(name_option, name);
        let Some(project) = parts.len().checked_sub(2).map(|at| parts[at]) else {
            return Ok(Named {
                args: vec![name],
                stdin: name_stdin,
            });
        };
        let (project, project_stdin) = option("--project", project);
        match (name_stdin, project_stdin) {
            // `az` has one standard input: the project is asked about first and
            // named by its id.
            (Some(name_stdin), Some(project_stdin)) => {
                let args = ["devops", "project", "show", "--detect", "true", &project];
                let args = args.map(str::to_owned).to_vec();
                let found = self.az_json(cwd, args, Some(&project_stdin)).await?;
                // Only a UUID goes into the next command.
                let id = found["id"].as_str();
                let id = id.filter(|id| UUID.as_ref().is_some_and(|uuid| uuid.is_match(id)));
                let id = id.ok_or_else(Unanswered::default)?;
                Ok(Named {
                    args: vec![name, format!("--project={id}")],
                    stdin: Some(name_stdin),
                })
            }
            (name_stdin, project_stdin) => Ok(Named {
                args: vec![name, project],
                stdin: name_stdin.or(project_stdin),
            }),
        }
    }

    pub(super) async fn azure(&self, cwd: &str, repository: &str) -> Result<Urls, Unanswered> {
        let named = self.azure_named(cwd, repository, "--repository").await?;
        let mut args = ["repos", "show", "--detect", "true"]
            .map(str::to_owned)
            .to_vec();
        args.extend(named.args);
        let found = self.az_json(cwd, args, named.stdin.as_deref()).await?;
        cloned_from(&found).ok_or_else(Unanswered::default)
    }
}

/// `normalizeRepositoryCloneUrls`.
fn cloned_from(found: &Value) -> Option<Urls> {
    let name = text(&found["name"])?;
    text(&found["webUrl"])?;
    let project = text(&found["project"]["name"]);
    Some(Urls {
        name_with_owner: match project {
            Some(project) => format!("{project}/{name}"),
            None => name,
        },
        url: text(&found["remoteUrl"])?,
        ssh_url: text(&found["sshUrl"])?,
    })
}
