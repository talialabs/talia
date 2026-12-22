//! `sourceControl.signInStart`, `.signInWait`, `.signInCancel` and
//! `.appAccess` (`driver.ts`, `GitHubAppAccess.ts`): signing in to the
//! server's GitHub App and what that sign-in reaches. The token itself is in
//! `github/app.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use crate::github::{Context, Credential, GitHub, GitHubError, RestRequest, SignInFailure};

const COVERAGE_TTL: i64 = 2 * 60_000;
const COVERAGE_FAILURE_TTL: i64 = 30_000;
const PAGE_SIZE: usize = 100;
const MAX_PAGES: usize = 10;
const PROVIDER: &str = "github";

/// The accounts and repositories the app is installed on.
#[derive(Default)]
struct Coverage {
    accounts: HashSet<String>,
    repositories: HashSet<String>,
}

#[derive(Clone)]
enum Known {
    Covers(std::sync::Arc<Coverage>),
    SignedOut,
    /// GitHub could not list the installations just now.
    Unknown,
}

#[derive(PartialEq, Eq)]
enum Reach {
    Covered,
    NotCovered,
    SignedOut,
    /// GitHub could not list the installations just now.
    Unknown,
}

pub struct SignIn {
    github: GitHub,
    coverage: Mutex<HashMap<String, (i64, Known)>>,
}

fn refused(provider: &str, host: &str, failure: SignInFailure) -> Value {
    json!({
        "_tag": "SourceControlSignInError",
        "provider": provider,
        "host": host,
        "reason": failure.reason,
        "detail": failure.detail,
    })
}

/// A provider without an app to sign in to.
fn only_github(input: &Value) -> Result<&str, Value> {
    let provider = input["provider"].as_str().unwrap_or_default();
    let host = input["host"].as_str().unwrap_or_default();
    if provider == PROVIDER {
        return Ok(host);
    }
    let detail =
        format!("This server cannot sign in to {provider}. Use a token or the host's CLI.");
    Err(refused(
        provider,
        host,
        SignInFailure {
            reason: "unsupported",
            detail,
        },
    ))
}

/// `owner/name` of a repository named as a URL, `host/owner/name` or
/// `owner/name.git`.
fn owner_and_name(repository: &str) -> String {
    let lower = repository.trim().to_lowercase();
    let trimmed = lower.strip_suffix('/').unwrap_or(&lower);
    let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let mut last: Vec<&str> = trimmed
        .rsplit(['/', ':'])
        .filter(|segment| !segment.is_empty())
        .take(2)
        .collect();
    last.reverse();
    last.join("/")
}

impl SignIn {
    #[must_use]
    pub fn new(github: GitHub) -> Self {
        Self {
            github,
            coverage: Mutex::default(),
        }
    }

    /// `sourceControl.signInStart`.
    ///
    /// # Errors
    ///
    /// Upstream's `SourceControlSignInError`.
    pub async fn start(&self, input: &Value) -> Result<Value, Value> {
        let host = only_github(input)?;
        let prompt = self.github.sign_in_start(host).await;
        let prompt = prompt.map_err(|failure| refused(PROVIDER, &host.to_lowercase(), failure))?;
        Ok(json!({
            "userCode": prompt.user_code,
            "verificationUri": prompt.verification_uri,
            "expiresAt": prompt.expires_at,
        }))
    }

    /// `sourceControl.signInWait`.
    ///
    /// # Errors
    ///
    /// Upstream's `SourceControlSignInError`.
    pub async fn wait(&self, input: &Value) -> Result<Value, Value> {
        let host = only_github(input)?.to_lowercase();
        self.github
            .sign_in_wait(&host)
            .await
            .map_err(|failure| refused(PROVIDER, &host, failure))?;
        // A new sign-in can reach other installations than the last one.
        self.held().remove(&host);
        let viewer = self.read(&host, "appViewer", "user").await;
        match viewer.as_ref().and_then(|user| user["login"].as_str()) {
            Some(login) => Ok(json!({ "account": login })),
            None => Err(refused(
                PROVIDER,
                &host,
                SignInFailure {
                    reason: "failed",
                    detail: "Signed in, but GitHub would not say which account it belongs to."
                        .to_owned(),
                },
            )),
        }
    }

    /// `sourceControl.signInCancel`.
    ///
    /// # Errors
    ///
    /// Upstream's `SourceControlSignInError`.
    pub async fn cancel(&self, input: &Value) -> Result<Value, Value> {
        let host = only_github(input)?;
        self.github.sign_in_cancel(host).await;
        Ok(Value::Null)
    }

    /// Whether the app's sign-in reaches a repository. A repository GitHub
    /// could not be asked about just now counts as reached, so nobody is
    /// nagged.
    pub async fn access(&self, input: &Value) -> Value {
        let status = |status: &str| json!({ "status": status });
        let host = input["host"].as_str().unwrap_or_default().to_lowercase();
        if input["provider"] != PROVIDER {
            return status("signed-out");
        }
        let repository = input["repository"].as_str().unwrap_or_default();
        match self.reach(&host, repository).await {
            Reach::Covered | Reach::Unknown => status("covered"),
            Reach::NotCovered => status("not-covered"),
            Reach::SignedOut => status("signed-out"),
        }
    }

    /// The credential for work kept to one repository (`credentialFor`). Kept
    /// work is handed on to no other, so only access the app is known to have
    /// keeps the app's sign-in.
    pub(crate) async fn credential_for(
        &self,
        host: &str,
        repository: &str,
    ) -> Result<Credential, GitHubError> {
        if self.reach(host, repository).await != Reach::Covered
            && let Ok(own) = self.github.own_credential(host, Some(repository)).await
        {
            return Ok(own);
        }
        self.github.credential(host, Some(repository)).await
    }

    /// Where the app's sign-in stands with a repository (`coverageFor`).
    async fn reach(&self, host: &str, repository: &str) -> Reach {
        if !self.github.app_enabled() {
            return Reach::SignedOut;
        }
        let host = host.to_lowercase();
        let coverage = match self.coverage(&host).await {
            Known::Covers(coverage) => coverage,
            Known::SignedOut => return Reach::SignedOut,
            Known::Unknown => return Reach::Unknown,
        };
        let repository = owner_and_name(repository);
        let owner = repository.split('/').next().unwrap_or_default();
        match coverage.accounts.contains(owner) || coverage.repositories.contains(&repository) {
            true => Reach::Covered,
            false => Reach::NotCovered,
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<String, (i64, Known)>> {
        self.coverage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn coverage(&self, host: &str) -> Known {
        let now = self.github.clock().now_millis();
        if let Some((until, known)) = self.held().get(host)
            && now < *until
        {
            return known.clone();
        }
        let known = self.installations(host).await;
        let lasts = match known {
            Known::Unknown => COVERAGE_FAILURE_TTL,
            _ => COVERAGE_TTL,
        };
        self.held()
            .insert(host.to_owned(), (now + lasts, known.clone()));
        known
    }

    /// Reads `path` as the app's sign-in; `None` when that fails.
    async fn read(&self, host: &str, operation: &str, path: &str) -> Option<Value> {
        let credential = self.github.app_credential(host).await.ok()??;
        let context = Context {
            pinned: Some(&credential),
            ..Context::new(host, operation).interactive(true)
        };
        let response = self.github.rest(&context, RestRequest::get(path)).await;
        response.ok()?.json()
    }

    async fn installations(&self, host: &str) -> Known {
        match self.github.app_credential(host).await {
            Ok(Some(_)) => {}
            Ok(None) => return Known::SignedOut,
            Err(_) => return Known::Unknown,
        }
        let mut installations = Vec::new();
        for page in 1..=MAX_PAGES {
            let path = format!("user/installations?per_page={PAGE_SIZE}&page={page}");
            let Some(listed) = self.read(host, "appInstallations", &path).await else {
                return Known::Unknown;
            };
            let Some(listed) = listed["installations"].as_array() else {
                return Known::Unknown;
            };
            installations.extend(listed.iter().cloned());
            if listed.len() < PAGE_SIZE {
                break;
            }
        }
        let mut coverage = Coverage::default();
        for installation in installations {
            let Some(login) = installation["account"]["login"].as_str() else {
                continue;
            };
            let login = login.to_lowercase();
            if installation["repository_selection"] == "all" {
                coverage.accounts.insert(login);
                continue;
            }
            let Some(id) = installation["id"].as_i64() else {
                continue;
            };
            for page in 1.. {
                // A list cut short counts as the whole account, rather than nag.
                if page > MAX_PAGES {
                    coverage.accounts.insert(login.clone());
                    break;
                }
                let path = format!(
                    "user/installations/{id}/repositories?per_page={PAGE_SIZE}&page={page}"
                );
                let listed = self.read(host, "appInstallationRepositories", &path).await;
                let Some(listed) = listed.as_ref().and_then(|l| l["repositories"].as_array())
                else {
                    return Known::Unknown;
                };
                let names = listed
                    .iter()
                    .filter_map(|repository| repository["full_name"].as_str())
                    .map(str::to_lowercase);
                coverage.repositories.extend(names);
                if listed.len() < PAGE_SIZE {
                    break;
                }
            }
        }
        Known::Covers(std::sync::Arc::new(coverage))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_repository_is_named_by_owner_and_name() {
        for name in [
            "Octo/Named",
            "github.com/octo/named",
            "https://github.com/octo/named.git",
            "git@github.com:octo/named.git/",
            "octo/named/",
        ] {
            assert_eq!(super::owner_and_name(name), "octo/named", "{name}");
        }
    }
}
