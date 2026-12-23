//! Repositories of the forges beside GitHub, as "Add project" looks them up
//! (upstream `getRepositoryCloneUrls` of each provider's driver).

mod api;
mod azure;
pub(crate) mod bitbucket;
mod cli;
mod forge;
mod gitlab;
mod http;
mod login;
mod origin;
mod token;

pub use api::{Api, ApiError};
pub use cli::{Call, Failure, Output, Processes, Tools};
pub use forge::{Forge, Reason as HostReason};
pub use http::{Http, HttpRequest, HttpResponse, Network, Unreachable};
pub(crate) use login::LoginError;
pub use login::{LoginSettings, Logins};
pub use token::Token;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use talia_git::GitDriver;
use talia_prims::Clock;

use crate::discovery;
use crate::forgejo::{ForgejoCli, Unpublished};
use crate::github::{HostSettings, Transport};
use crate::gitlab::Glab;

pub(crate) use bitbucket::{Asked, Configured, slug as bitbucket_slug, user as bitbucket_user};
pub(crate) use origin::OriginCli;

/// Where a repository is cloned from.
pub(crate) struct Urls {
    pub(crate) name_with_owner: String,
    pub(crate) url: String,
    pub(crate) ssh_url: String,
}

/// Why a forge did not say, or did not make a repository. `told` is what upstream passes on to the reader;
/// without it the reader gets upstream's one sentence for every failure.
#[derive(Debug, Default)]
pub(crate) struct Unanswered {
    pub(crate) told: Option<String>,
}

impl Unanswered {
    fn told(told: impl Into<String>) -> Self {
        Self {
            told: Some(told.into()),
        }
    }

    /// `repositoryNotFoundDetail`.
    fn not_found(repository: &str) -> Self {
        Self::told(format!(
            "Repository {} was not found. Check the owner and name and try again.",
            transport_safe(repository)
        ))
    }
}

/// The accounts and programs the forges are asked with.
pub(crate) struct Hosted {
    env: HashMap<String, String>,
    git: GitDriver,
    clock: Arc<dyn Clock>,
    settings: Arc<dyn HostSettings>,
    glab: Glab,
    forgejo: ForgejoCli,
    pub(crate) origin: OriginCli,
    http: Transport,
}

impl Hosted {
    /// Forgejo's `createRepository`. `server_cwd` is where discovery asks who
    /// is signed in.
    pub(crate) async fn create_on_forgejo(
        &self,
        server_cwd: &Path,
        cwd: &str,
        asked: &str,
        private: bool,
    ) -> Result<Urls, Unpublished> {
        let clock = Arc::clone(&self.clock);
        let shown = discovery::forgejo_account_host(&self.forgejo, clock, server_cwd).await;
        let shown = shown.as_deref();
        self.forgejo
            .create_repository(cwd, asked, private, shown)
            .await
    }

    pub(crate) fn new(
        env: HashMap<String, String>,
        git: GitDriver,
        clock: Arc<dyn Clock>,
        settings: Arc<dyn HostSettings>,
    ) -> Self {
        Self {
            glab: Glab::new(env.clone(), git.clone(), Arc::clone(&clock)),
            forgejo: ForgejoCli::new(env.clone(), Arc::clone(&clock)),
            origin: OriginCli::new(env.clone(), Arc::clone(&clock)),
            http: Transport::default(),
            env,
            git,
            clock,
            settings,
        }
    }

    /// Where `repository` of `provider` is cloned from, asked in `cwd`.
    pub(crate) async fn clone_urls(
        &self,
        provider: &str,
        cwd: &str,
        repository: &str,
    ) -> Result<Urls, Unanswered> {
        match provider {
            "gitlab" => self.gitlab(cwd, repository).await,
            "bitbucket" => self.bitbucket(repository).await,
            "azure-devops" => self.azure(cwd, repository).await,
            "cursor-origin" => self.origin.looked_up(cwd, repository).await,
            "forgejo" => {
                let found = self.forgejo.looked_up(cwd, repository).await;
                found.map_err(|(error, name)| match error {
                    crate::forgejo::ForgejoError::NotFound => Unanswered::not_found(&name),
                    _ => Unanswered::default(),
                })
            }
            _ => Err(Unanswered::default()),
        }
    }
}

/// `transportSafeSourceControlErrorValue`: what somebody typed, fit to be sent
/// in an error: no control characters and no secrets of a URL.
fn transport_safe(value: &str) -> String {
    const LIMIT: usize = 256;
    let printable = value.replace(|c: char| c < ' ' || c == '\x7f', " ");
    let space = |c: char| talia_prims::js::trim(c.encode_utf8(&mut [0; 4])).is_empty();
    let words = printable.split(space).filter(|word| !word.is_empty());
    let mut safe = words.collect::<Vec<_>>().join(" ");
    if let Ok(mut url) = url::Url::parse(&safe) {
        // Both fail only for a URL that has no place for them.
        let _ = url.set_username("");
        let _ = url.set_password(None);
        url.set_query(None);
        url.set_fragment(None);
        safe = url.into();
    }
    let mut units = 0;
    let end = safe.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > LIMIT
    });
    if let Some((end, _)) = end {
        safe.truncate(end);
    }
    safe
}

/// A string of an answer that holds something, trimmed (`TrimmedNonEmptyString`).
fn text(value: &serde_json::Value) -> Option<String> {
    let text = talia_prims::js::trim(value.as_str()?);
    (!text.is_empty()).then(|| text.to_owned())
}
