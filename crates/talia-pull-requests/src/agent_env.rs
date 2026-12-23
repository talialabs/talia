//! `GH_TOKEN` for an agent in a checkout whose repository Settings read as a
//! chosen `gh` login, so that the agent's own `gh` acts as that account too
//! (`gitHubAgentEnvironment.ts`).
//!
//! This hands out a login. Every doubt ends in nothing: a repository that
//! cannot be read, no choice for it in Settings, a `gh` that does not hold the
//! chosen login. Only github.com and GHE.com, because `gh` sends `GH_TOKEN` to
//! whatever such host a command names, while an Enterprise Server keeps `gh`'s
//! own login of that host. A token saved in Settings or one of the server's
//! environment outranks the choice and is never handed over.

use std::path::Path;
use std::time::Duration;

use talia_git::{GitDriver, Invoke};
use talia_provider::Secret;

use crate::github::GitHub;
use crate::repository::{self, Locator};

const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Which login an agent of a checkout is given.
#[derive(Clone)]
pub struct AgentLogins {
    git: GitDriver,
    github: GitHub,
}

impl AgentLogins {
    pub fn new(git: GitDriver, github: GitHub) -> Self {
        Self { git, github }
    }

    /// The token of the login Settings chose for the repository `gh` would act
    /// on in `cwd`. `None` leaves the agent its own `gh` login.
    pub async fn token_for(&self, cwd: &Path) -> Option<Secret> {
        let locator = self.repository_of(cwd).await?;
        let repository = locator.name_with_owner();
        self.github
            .token_for_agent(&locator.host, &repository)
            .await
    }

    /// `GH_REPO`, then the remotes.
    async fn repository_of(&self, cwd: &Path) -> Option<Locator> {
        let default_host = self.github.variable("GH_HOST");
        let default_host = default_host
            .as_deref()
            .unwrap_or("github.com")
            .to_lowercase();
        let named = self.github.variable("GH_REPO").and_then(|selector| {
            repository::parse_selector(talia_prims::js::trim(&selector), &default_host)
        });
        if named.is_some() {
            return named;
        }
        let read = async |args: &[&str]| {
            let invoke = Invoke::new("GitHubAgentEnvironment.resolveRepository", cwd, args)
                .allow_failure()
                .timeout(GIT_TIMEOUT)
                .max_output(1024 * 1024);
            let done = self.git.run(invoke).await.ok();
            done.filter(|done| done.exit_code == 0)
                .map(|done| done.stdout)
                .unwrap_or_default()
        };
        let (listing, resolved) = tokio::join!(
            read(&["remote", "-v"]),
            read(&["config", "--get-regexp", r"^remote\..*\.gh-resolved$"]),
        );
        repository::resolve(&listing, &resolved, None, &default_host).1
    }
}
