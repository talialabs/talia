//! What can go wrong between talia and GitHub, in upstream's words
//! (`GitHubRequestPolicy.ts`, `GitHubCredentials.ts`,
//! `SourceControlRateLimit.ts`).

use talia_prims::DateTimeUtc;

/// Where a credential came from. Safe to show, unlike the token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Settings,
    Env,
    Gh,
    /// The sign-in to the server's GitHub App.
    App,
}

const SETTINGS: &str = "Settings → Source control & issues";

/// Follows the access hint in errors an agent reads.
pub(crate) const ACCESS_HINT_STAKES: &str = "Until then T3 Code's own features stay broken for this repository, even if gh in a shell works, so the user needs to know.";

/// `credentialAccessHint`: which credential was refused and where to change it.
pub fn credential_access_hint(host: &str, source: Option<Source>, account: Option<&str>) -> String {
    let as_account = account
        .map(|account| format!(" (account {account})"))
        .unwrap_or_default();
    match source {
        Some(Source::Gh) => {
            let used = account.map_or_else(
                || "the active gh account".to_owned(),
                |account| format!("the gh account {account}"),
            );
            format!(
                "T3 Code used {used} for {host}. If another account can see it, pick that account in {SETTINGS}."
            )
        }
        Some(Source::Settings) => format!(
            "T3 Code used the token saved in Settings for {host}{as_account}. If another account can see it, replace the token in {SETTINGS}."
        ),
        Some(Source::Env) => format!(
            "T3 Code used the server's environment token for {host}{as_account}, which outranks the account picked in {SETTINGS}. If another account can see it, change or unset that token."
        ),
        Some(Source::App) => format!(
            "T3 Code used its T3 Code for GitHub sign-in for {host}{as_account}, which reaches only repositories where the app is installed. Change how T3 Code signs in under {SETTINGS}."
        ),
        None => format!("If another GitHub account can see it, pick that account in {SETTINGS}."),
    }
}

/// `SourceControlRateLimit.retryHint`.
pub fn retry_hint(retry_at: i64) -> String {
    match DateTimeUtc::from_millis(retry_at) {
        Some(time) => format!("Retry at {}.", time.format_iso()),
        None => "Retry later.".to_owned(),
    }
}

/// Why there is no token for a host.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CredentialError {
    #[error(
        "No GitHub credential for {host}: set GH_TOKEN, or install the GitHub CLI and run `gh auth login`."
    )]
    CliMissing { host: String },
    #[error("{}", not_signed_in(host, account.as_deref()))]
    NotSignedIn {
        host: String,
        account: Option<String>,
    },
    #[error("GitHub host {host} is turned off in Settings → Source control & issues.")]
    HostDisabled { host: String },
    #[error(
        "The GitHub CLI could not hand over a credential for {host}. Check `gh auth status` on the server."
    )]
    CliFailed { host: String },
    #[error(
        "The GitHub CLI did not hand over a credential for {host} within {seconds} seconds. The server may be overloaded; try again."
    )]
    CliTimeout { host: String, seconds: u64 },
    #[error(
        "Could not read the credential from the secret provider \"{provider}\". Unlock or fix it in Settings, then try again."
    )]
    SecretUnresolved { provider: String },
    #[error(
        "Could not refresh the T3 Code for GitHub sign-in for {host}. Check the server's connection to GitHub, or sign in again in Settings → Source control & issues."
    )]
    AppSession { host: String },
}

fn not_signed_in(host: &str, account: Option<&str>) -> String {
    match account {
        None => {
            format!("No GitHub credential for {host}: run `gh auth login --hostname {host}`.")
        }
        Some(account) => format!(
            "No GitHub credential for {account} on {host}: run `gh auth login --hostname {host}` for that account or pick another in Settings → Source control & issues."
        ),
    }
}

impl CredentialError {
    /// Upstream's `_tag`.
    pub fn tag(&self) -> &'static str {
        match self {
            Self::CliMissing { .. } => "GitHubCliMissingError",
            Self::NotSignedIn { .. } => "GitHubNotSignedInError",
            Self::HostDisabled { .. } => "GitHubHostDisabledError",
            Self::CliFailed { .. } => "GitHubCliFailedError",
            Self::CliTimeout { .. } => "GitHubCliTimeoutError",
            Self::SecretUnresolved { .. } => "SettingsSecretUnresolvedError",
            Self::AppSession { .. } => "GitHubAppSessionError",
        }
    }
}

/// A request to GitHub that gave no usable answer.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum GitHubError {
    #[error(transparent)]
    Credential(#[from] CredentialError),
    #[error("Could not reach GitHub at {host}.")]
    Request {
        host: String,
        operation: String,
        cause: String,
    },
    #[error(
        "GitHub refused the credential for {host}. Run `gh auth login --hostname {host}` and retry."
    )]
    Authentication { host: String, operation: String },
    #[error("GitHub API rate limit exceeded.")]
    RateLimit {
        host: String,
        operation: String,
        retry_at: Option<i64>,
        resource: Option<String>,
    },
    #[error("{}", self.not_found_message())]
    NotFound {
        host: String,
        operation: String,
        errors: Vec<String>,
        credential: Option<Source>,
        account: Option<String>,
        /// GitHub read the repository and missed something in it, so the
        /// credential is not why.
        repository_visible: bool,
    },
    #[error("{}", response_message(*status, errors))]
    Response {
        host: String,
        operation: String,
        status: u16,
        errors: Vec<String>,
        /// The `type` of each GraphQL error.
        types: Vec<Option<String>>,
    },
    /// `SourceControlRateLimitPausedError`: no request is made until then.
    #[error("github requests to {host} are paused due to a rate limit. {}", retry_hint(*retry_at))]
    Paused {
        host: String,
        resource: Option<String>,
        retry_at: i64,
    },
}

fn response_message(status: u16, errors: &[String]) -> String {
    if errors.is_empty() {
        format!("GitHub returned HTTP {status}.")
    } else {
        format!("GitHub returned an error: {}", errors.join("; "))
    }
}

impl GitHubError {
    pub fn tag(&self) -> &'static str {
        match self {
            Self::Credential(error) => error.tag(),
            Self::Request { .. } => "GitHubApiRequestError",
            Self::Authentication { .. } => "GitHubApiAuthenticationError",
            Self::RateLimit { .. } => "GitHubApiRateLimitError",
            Self::NotFound { .. } => "GitHubApiNotFoundError",
            Self::Response { .. } => "GitHubApiResponseError",
            Self::Paused { .. } => "SourceControlRateLimitPausedError",
        }
    }

    fn said(errors: &[String]) -> String {
        if errors.is_empty() {
            String::new()
        } else {
            format!(" GitHub said: {}", errors.join("; "))
        }
    }

    /// What is missing, for a caller that knows the credential can read the
    /// repository (`withinRepository`).
    pub fn within_repository(&self) -> String {
        match self {
            Self::NotFound { errors, .. } => format!(
                "GitHub could not find the requested resource.{}",
                Self::said(errors)
            ),
            other => other.to_string(),
        }
    }

    /// Which credential was refused and where to change it; none when it read
    /// the repository (`accessHint`).
    pub fn access_hint(&self) -> Option<String> {
        match self {
            Self::NotFound {
                host,
                credential,
                account,
                repository_visible: false,
                ..
            } => Some(credential_access_hint(
                host,
                *credential,
                account.as_deref(),
            )),
            _ => None,
        }
    }

    fn not_found_message(&self) -> String {
        let Self::NotFound { errors, .. } = self else {
            return String::new();
        };
        match self.access_hint() {
            None => self.within_repository(),
            Some(hint) => format!(
                "GitHub could not find the requested resource, or the credential cannot see it.{} {hint} {ACCESS_HINT_STAKES}",
                Self::said(errors)
            ),
        }
    }

    /// `isForbiddenResponse`: GraphQL reports a refusal as typed errors on an
    /// HTTP 200.
    pub fn is_forbidden(&self) -> bool {
        match self {
            Self::Response { status, types, .. } => {
                *status == 403
                    || (types.iter().any(|t| t.as_deref() == Some("FORBIDDEN"))
                        && types
                            .iter()
                            .all(|t| matches!(t.as_deref(), Some("FORBIDDEN" | "NOT_FOUND"))))
            }
            _ => false,
        }
    }
}
