//! Why the pull requests of a branch could not be listed, as upstream says it:
//! `SourceControlProviderError`'s message around the detail of the GitHub
//! (`fromGitHubApiError`) or GitLab (`GitLabCli.ts`) provider. Nothing of what
//! a program printed goes into it.

use talia_prims::DateTimeUtc;

use crate::github::{ACCESS_HINT_STAKES, CredentialError, GitHubError};
use crate::gitlab::GlabError;
use crate::repository::Locator;

fn said(provider: &str, detail: &str) -> String {
    format!("Source control provider {provider} failed in listChangeRequests: {detail}")
}

pub(super) fn gitlab(error: GlabError) -> String {
    match error {
        GlabError::Unreadable => said("gitlab", "GitLab CLI returned invalid MR list JSON."),
        // A listing is about no merge request, so "not found" is only a failed command.
        GlabError::NotFound => said("gitlab", &GlabError::Failed.to_string()),
        error => said("gitlab", &error.to_string()),
    }
}

pub(super) fn github(error: &GitHubError, repository: &Locator) -> String {
    let limited = |retry_at: Option<i64>| {
        let reset = retry_at.and_then(DateTimeUtc::from_millis).map_or_else(
            || "when the limit resets".to_owned(),
            |time| {
                let time: String = time.format_iso().chars().take(19).collect();
                format!("at {} UTC", time.replace('T', " "))
            },
        );
        format!("GitHub API rate limit exceeded. Requests resume {reset}.")
    };
    let detail = match error {
        GitHubError::Credential(CredentialError::CliMissing { .. }) => {
            "No GitHub credential on the server. Set GH_TOKEN, or install the GitHub CLI and run `gh auth login`.".to_owned()
        }
        GitHubError::Authentication { .. } => {
            "GitHub is not authenticated. Run `gh auth login` (or set GH_TOKEN) and retry.".to_owned()
        }
        GitHubError::RateLimit { retry_at, .. } => limited(*retry_at),
        GitHubError::Paused { retry_at, .. } => limited(Some(*retry_at)),
        GitHubError::NotFound { .. } => {
            let Locator { host, owner, name } = repository;
            let unreadable = format!(
                "GitHub could not find the repository {owner}/{name} on {host}, or the credential cannot see it."
            );
            match error.access_hint() {
                None => unreadable,
                Some(hint) => format!("{unreadable} {hint} {ACCESS_HINT_STAKES}"),
            }
        }
        other => other.to_string(),
    };
    said("github", &detail)
}
