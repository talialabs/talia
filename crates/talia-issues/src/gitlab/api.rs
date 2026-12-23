//! `glab api` (`GitLabCli.ts`): the login is `glab`'s own.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_prims::js::trim;

use crate::cli::{Call, Failure, Output, Tools};
use crate::tracker::{Reason, TrackerError};

use super::shape::Unreadable;

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT: usize = 1_000_000;

/// The login of `glab`'s default host, which it would send to whichever host a
/// command names.
const TOKEN_VARIABLES: [&str; 3] = ["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN"];

fn host_of(value: &str) -> String {
    let value = trim(value).to_lowercase();
    let value = match value.split_once("://") {
        Some((scheme, rest))
            if scheme.starts_with(|c: char| c.is_ascii_lowercase())
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) =>
        {
            rest
        }
        _ => value.as_str(),
    };
    value.split('/').next().unwrap_or_default().to_owned()
}

fn error(reason: Reason, detail: impl Into<String>) -> TrackerError {
    TrackerError {
        reason,
        detail: detail.into(),
        retry_at: None,
    }
}

/// Why `glab` failed, from what it printed, which goes nowhere else
/// (`classifyGlabFailure`, `classifyNonZeroExit`).
fn failed(stderr: &str) -> TrackerError {
    let printed = stderr.to_lowercase();
    let says = |words: &[&str]| words.iter().any(|word| printed.contains(word));
    let signed_out = says(&[
        "glab auth login",
        "invalid_grant",
        "authentication failed",
        "not logged in",
        "no oauth token",
        "unauthorized",
    ]);
    if signed_out {
        return error(
            Reason::Unauthenticated,
            "GitLab CLI is not authenticated. Run `glab auth login` and retry.",
        );
    }
    let limited = says(&[
        "api rate limit",
        "rate limit exceeded",
        "secondary rate limit",
        "too many requests",
        "http 429",
    ]);
    match limited {
        true => error(Reason::RateLimited, "GitLab API rate limit exceeded."),
        false => error(Reason::Failed, "GitLab CLI command failed."),
    }
}

/// `glab` run for one project's checkout and host.
#[derive(Clone, Copy)]
pub(super) struct Glab<'a> {
    pub tools: &'a Arc<dyn Tools>,
    pub cwd: &'a str,
    pub host: &'a str,
}

/// One request of the REST or GraphQL API.
pub(super) struct Request<'a> {
    pub path: &'a str,
    pub method: Option<&'a str>,
    pub body: Option<Value>,
    /// With the response's headers before its body.
    pub headers: bool,
    pub max_output: usize,
}

impl<'a> Request<'a> {
    pub fn get(path: &'a str) -> Self {
        Self {
            path,
            method: None,
            body: None,
            headers: false,
            max_output: MAX_OUTPUT,
        }
    }

    pub fn send(method: &'a str, path: &'a str, body: Option<Value>) -> Self {
        Self {
            method: Some(method),
            body,
            ..Self::get(path)
        }
    }

    pub fn paged(path: &'a str) -> Self {
        Self {
            headers: true,
            ..Self::get(path)
        }
    }
}

impl Glab<'_> {
    pub async fn run(&self, request: Request<'_>) -> Result<Output, TrackerError> {
        let mut args = vec!["api".to_owned(), request.path.to_owned()];
        if request.headers {
            args.push("--include".into());
        }
        if let Some(method) = request.method {
            args.extend(["--method".to_owned(), method.to_owned()]);
        }
        // A body goes in on stdin, as argv is visible to every process.
        let stdin = request.body.as_ref().map(talia_json::stringify);
        if stdin.is_some() {
            let json = ["--input", "-", "--header", "Content-Type: application/json"];
            args.extend(json.map(ToOwned::to_owned));
        }
        // `glab` may otherwise prefer another remote of the checkout.
        let mut env = vec![("GITLAB_HOST", self.host.to_owned())];
        let default = self.tools.env("GITLAB_HOST");
        let default = default.as_deref().map(trim).filter(|host| !host.is_empty());
        if host_of(self.host) != host_of(default.unwrap_or("gitlab.com")) {
            env.extend(TOKEN_VARIABLES.map(|name| (name, String::new())));
        }
        let call = Call {
            program: "glab",
            args,
            cwd: self.cwd.to_owned(),
            env,
            stdin,
            timeout: TIMEOUT,
            max_output: request.max_output,
        };
        self.tools.run(call).await.map_err(|failure| match failure {
            Failure::Missing => error(
                Reason::MissingTool,
                "GitLab CLI (`glab`) is required but not available on PATH.",
            ),
            Failure::Exit { stderr } => failed(&stderr),
            Failure::TimedOut | Failure::Broken => {
                error(Reason::Failed, "GitLab CLI command failed.")
            }
        })
    }

    /// Runs the request and reads its answer, whose failure names `operation`.
    pub async fn read<T>(
        &self,
        operation: &str,
        request: Request<'_>,
        decode: impl FnOnce(&str) -> Result<T, Unreadable>,
    ) -> Result<T, TrackerError> {
        let output = self.run(request).await?;
        decode(trim(&output.stdout)).map_err(|Unreadable| unreadable(operation))
    }
}

pub(super) fn unreadable(operation: &str) -> TrackerError {
    error(
        Reason::Failed,
        format!("GitLab returned an unreadable {operation} response."),
    )
}
