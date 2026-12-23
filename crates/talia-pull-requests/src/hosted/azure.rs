//! Azure DevOps, over `az` and its DevOps extension (`AzureDevOpsCli`).
//! `az` reads an argument that starts with `@` as a file of this machine, so
//! such a value goes over standard input or is refused.

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use talia_git::Invoke;
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;
use url::Url;

use super::{Hosted, Unanswered, Urls, text};
use crate::remote::encode_component;

/// Endpoint security that scans each of the files `az` opens can make it take a
/// minute to start.
const TIMEOUT: Duration = Duration::from_secs(120);
const MAX_BYTES: usize = 8 * 1024 * 1024;

fn pattern(source: &str) -> Option<Regex> {
    Regex::new(source).ok()
}

static SCP: LazyLock<Option<Regex>> = LazyLock::new(|| pattern(r"(?s)^(?:[^@/]+@)?([^/:]+):(.+)$"));
static LEGACY_HOST: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^([^.]+)\.visualstudio\.com$"));
static LABEL: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?$"));
static REMOTE_LINE: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^(\S+)\t(\S+(?: +\S+)*?) \((fetch|push)\)(?: \[[^\[\]]+\])?$"));

/// What a remote says of its repository (`scopeFromRemoteUrl`).
pub(super) struct Scope {
    organization: String,
    project: String,
    repository: String,
}

fn scope_of(remote: &str) -> Option<Scope> {
    let scp = SCP.as_ref().and_then(|scp| scp.captures(remote));
    let spelled = match scp {
        Some(found) if !remote.contains("://") => format!("ssh://{}/{}", &found[1], &found[2]),
        _ => remote.to_owned(),
    };
    let url = Url::parse(&spelled).ok()?;
    if url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let host = url.host_str()?;
    let legacy = host.ends_with(".visualstudio.com");
    let path = url.path().strip_prefix('/').unwrap_or(url.path());
    let mut parts = path
        .trim_end_matches('/')
        .split('/')
        .map(|part| talia_prims::js::decode_uri_component(part).ok())
        .collect::<Option<Vec<String>>>()?;
    let next = |parts: &mut Vec<String>| (!parts.is_empty()).then(|| parts.remove(0));
    let organization = match url.scheme() {
        "ssh" if host == "ssh.dev.azure.com" || host == "vs-ssh.visualstudio.com" => {
            if parts.len() != 4 || next(&mut parts)? != "v3" {
                return None;
            }
            next(&mut parts)?
        }
        "https" => {
            let organization = if host == "dev.azure.com" {
                next(&mut parts)?
            } else {
                let found = LEGACY_HOST.as_ref()?.captures(host)?;
                if parts
                    .first()
                    .is_some_and(|first| first.eq_ignore_ascii_case("defaultcollection"))
                {
                    parts.remove(0);
                }
                found[1].to_owned()
            };
            if parts.len() == 2 && parts[0] == "_git" && !parts[1].is_empty() {
                parts.insert(0, parts[1].clone());
            }
            if parts.len() != 3 || parts[1] != "_git" {
                return None;
            }
            parts.remove(1);
            organization
        }
        _ => return None,
    };
    let [project, repository] = <[String; 2]>::try_from(parts).ok()?;
    let unfit = |part: &String| {
        part.is_empty()
            || part.starts_with('@')
            || part.contains(|c: char| c.is_control() || c == '/' || c == '\\')
    };
    if [&organization, &project, &repository]
        .into_iter()
        .any(unfit)
        || legacy && !LABEL.as_ref()?.is_match(&organization)
    {
        return None;
    }
    // `az` keys an organization's credentials by the family of its host.
    let organization = match legacy {
        true => format!("https://{organization}.visualstudio.com"),
        false => format!("https://dev.azure.com/{}", encode_component(&organization)),
    };
    Some(Scope {
        organization,
        project,
        repository,
    })
}

/// The remote that scopes `az` (`primaryRemoteUrl`): `origin`, else the first
/// that names an Azure repository.
fn primary_remote(listing: &str) -> Option<String> {
    if !listing.ends_with('\n') {
        return None;
    }
    let mut remotes: Vec<(String, String)> = Vec::new();
    for line in listing.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let found = REMOTE_LINE.as_ref()?.captures(line)?;
        if &found[3] == "fetch" && !remotes.iter().any(|(name, _)| name == &found[1]) {
            remotes.push((found[1].to_owned(), found[2].to_owned()));
        }
    }
    let origin = remotes.iter().find(|(name, _)| name == "origin");
    origin
        .or_else(|| remotes.iter().find(|(_, url)| scope_of(url).is_some()))
        .map(|(_, url)| url.clone())
}

/// `textOption`.
fn option(name: &str, value: &str) -> (String, Option<String>) {
    match value.starts_with('@') {
        true => (format!("{name}=@-"), Some(value.to_owned())),
        false => (format!("{name}={value}"), None),
    }
}

/// The options that name `repository`, and what goes over standard input.
pub(super) struct Named {
    args: Vec<String>,
    stdin: Option<String>,
}

impl Hosted {
    /// `az` with `args`, scoped to the Azure remote of `cwd` where it would
    /// look for itself: a Windows `az` in WSL cannot read the server's checkout.
    pub(super) async fn az(
        &self,
        cwd: &str,
        mut args: Vec<String>,
        stdin: Option<&str>,
    ) -> Result<String, Unanswered> {
        let detects = args.iter().position(|arg| arg == "--detect");
        let detects = detects.filter(|at| {
            args.first().is_some_and(|first| first != "account")
                && args.get(at + 1).is_some_and(|value| value == "true")
                && !args.iter().any(|arg| {
                    let name = arg.split('=').next().unwrap_or(arg);
                    name == "--organization" || name == "--org"
                })
        });
        if let Some(at) = detects
            && let Some(scope) = self.remote_scope(cwd).await
        {
            let project_command = args[0] == "repos"
                && (args.get(1).is_some_and(|a| a == "show" || a == "create")
                    || args.get(1).is_some_and(|a| a == "pr")
                        && args.get(2).is_some_and(|a| a == "list" || a == "create"));
            let created = args.get(1).is_some_and(|a| a == "create");
            let has = |names: [&str; 2], args: &[String]| {
                args.iter().any(|arg| {
                    let name = arg.split('=').next().unwrap_or(arg);
                    names.contains(&name)
                })
            };
            args[at + 1] = "false".to_owned();
            args.extend(["--organization".to_owned(), scope.organization]);
            if project_command {
                if !has(["--project", "-p"], &args) {
                    args.push(format!("--project={}", scope.project));
                }
                if !created && !has(["--repository", "-r"], &args) {
                    args.push(format!("--repository={}", scope.repository));
                }
            }
        }
        self.run_az(cwd, &args, stdin).await
    }

    async fn remote_scope(&self, cwd: &str) -> Option<Scope> {
        let listing = Invoke::new(
            "AzureDevOpsCli.resolveScope",
            Path::new(cwd),
            ["remote", "-v"],
        )
        .allow_failure()
        .timeout(TIMEOUT)
        .max_output(64 * 1024);
        let done = self.git.run(listing).await.ok()?;
        scope_of(&primary_remote(&done.stdout)?)
    }

    async fn run_az(
        &self,
        cwd: &str,
        args: &[String],
        stdin: Option<&str>,
    ) -> Result<String, Unanswered> {
        let mut command = Command::new("az");
        command
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(&self.env)
            .stdin(match stdin {
                Some(_) => Stdio::piped(),
                None => Stdio::null(),
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // `PATH` of the server's environment is where `az` is looked for.
        if let Some(path) = self.env.get("PATH") {
            command.env("PATH", OsString::from(path));
        }
        let mut child = command.spawn().map_err(|_| Unanswered::default())?;
        let input = child.stdin.take();
        let written = async {
            if let (Some(mut input), Some(text)) = (input, stdin) {
                // A command that failed early need not read it all.
                let _ = input.write_all(text.as_bytes()).await;
            }
        };
        let exchange = async { tokio::join!(written, child.wait_with_output()).1 };
        let output = talia_prims::timeout(self.clock.as_ref(), TIMEOUT, exchange)
            .await
            .and_then(Result::ok)
            .ok_or_else(Unanswered::default)?;
        if !output.status.success() || output.stdout.len() > MAX_BYTES {
            return Err(Unanswered::default());
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }

    /// `az … --only-show-errors --output json`, read.
    async fn az_json(
        &self,
        cwd: &str,
        mut args: Vec<String>,
        stdin: Option<&str>,
    ) -> Result<Value, Unanswered> {
        args.extend(["--only-show-errors", "--output", "json"].map(str::to_owned));
        let printed = self.az(cwd, args, stdin).await?;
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
                let id = text(&found["id"]).ok_or_else(Unanswered::default)?;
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
