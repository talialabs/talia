//! Which token a request to GitHub carries (`GitHubCredentials.ts`,
//! `gitHubCliProcess.ts`): a token saved in Settings, else `GH_TOKEN` and its
//! relatives, else what `gh` holds. The app sign-in of upstream's own GitHub
//! App is not built, so it is never signed in.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};
use talia_kernel::{SecretReader, read_secret, secret_reference};
use talia_prims::Clock;
use talia_provider::Secret;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::Semaphore;

use super::errors::{CredentialError, Source};

const TOKEN_TTL: i64 = 5 * 60_000;
const MISSING_TTL: i64 = 10_000;
/// Every `gh` run on the server shares this (`GH_PROCESS_CONCURRENCY`).
const GH_CONCURRENCY: usize = 4;
const CACHE_CAPACITY: usize = 32;

/// The GitHub part of the server settings.
pub trait HostSettings: Send + Sync {
    /// `sourceControlHosts.github` and `secretProviders`, with the secrets the
    /// settings hold filled in. `Null` when there are none.
    fn github(&self) -> (Value, Value);

    /// `sourceControlHosts.bitbucket` and `secretProviders`, likewise.
    fn bitbucket(&self) -> (Value, Value) {
        (Value::Null, Value::Null)
    }

    /// What reads a saved token that names a secret in one of those providers.
    fn secrets(&self) -> Option<Arc<dyn SecretReader>> {
        None
    }
}

/// No settings: every host is enabled and nothing is saved.
pub struct NoSettings;

impl HostSettings for NoSettings {
    fn github(&self) -> (Value, Value) {
        (Value::Null, Value::Null)
    }
}

/// A token and whose it is.
#[derive(Clone)]
pub struct Credential {
    token: Arc<str>,
    pub source: Source,
    /// The `gh` login the token belongs to, when `gh` named it.
    pub account: Option<String>,
    /// Names the token in cache keys and pauses without giving it away.
    pub fingerprint: String,
}

impl Credential {
    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    pub(super) fn new(host: &str, token: String, source: Source, account: Option<String>) -> Self {
        let digest = Sha256::digest(token.as_bytes());
        let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
        Self {
            fingerprint: format!("{host}:{hex}"),
            token: token.into(),
            source,
            account,
        }
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credential")
            .field("source", &self.source)
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

/// `normalizeHost`: the form hosts are compared in.
pub fn normalize_host(host: &str) -> String {
    host.trim().to_lowercase()
}

/// `isGitHubHost`: API addresses are built from the host text, so anything but a
/// bare host name could send a token somewhere else.
pub fn is_github_host(host: &str) -> bool {
    fn label(label: &str) -> bool {
        let ends =
            |c: Option<char>| c.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        ends(label.chars().next())
            && ends(label.chars().last())
            && label
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    }
    let (name, port) = match host.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    let port_ok = port.is_none_or(|port| {
        (1..=5).contains(&port.len()) && port.bytes().all(|b| b.is_ascii_digit())
    });
    port_ok && !name.is_empty() && name.split('.').all(label)
}

/// Hosts `gh` treats like github.com for `GH_TOKEN`.
pub fn is_github_dot_com(host: &str) -> bool {
    host == "github.com" || host.ends_with(".ghe.com")
}

/// `environmentToken`. `GH_ENTERPRISE_TOKEN` is for the host `GH_HOST` names
/// and no other, so a remote URL cannot draw it out.
pub fn environment_token(host: &str, env: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if !is_github_host(host) {
        return None;
    }
    let names: &[&str] = if is_github_dot_com(host) {
        &["GH_TOKEN", "GITHUB_TOKEN"]
    } else if env("GH_HOST").is_some_and(|h| h.trim().to_lowercase() == host) {
        &["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"]
    } else {
        &[]
    };
    names.iter().find_map(|name| {
        let value = env(name)?;
        let value = talia_prims::js::trim(&value);
        (!value.is_empty()).then(|| value.to_owned())
    })
}

/// The GitHub entry of the settings as upstream's decoder reads it: hosts,
/// owners and repositories are trimmed and lowercased, of keys that then
/// collide the last stays, and names of logins are trimmed. An entry with an
/// empty key or an empty login cannot be decoded, and upstream then reads it as
/// `Null`: nothing saved for GitHub at all.
#[must_use]
pub fn decoded_settings(entry: &Value) -> Value {
    decoded(entry).unwrap_or_default()
}

fn decoded(entry: &Value) -> Option<Value> {
    let mut entry = entry.as_object()?.clone();
    if let Some(hosts) = entry.get_mut("hosts") {
        *hosts = keyed(hosts, |choice| {
            let mut choice = choice.as_object()?.clone();
            for (field, value) in &mut choice {
                match field.as_str() {
                    "account" => *value = login(value)?,
                    "owners" | "repositories" => *value = keyed(value, login)?,
                    _ => {}
                }
            }
            Some(Value::Object(choice))
        })?;
    }
    for field in ["tokens", "signIns"] {
        if let Some(by_host) = entry.get_mut(field) {
            *by_host = keyed(by_host, |value| Some(value.clone()))?;
        }
    }
    Some(Value::Object(entry))
}

/// A table under its keys as they are compared, each value read by `read`.
fn keyed(table: &Value, read: impl Fn(&Value) -> Option<Value>) -> Option<Value> {
    let mut found = serde_json::Map::new();
    for (key, value) in table.as_object()? {
        let key = talia_prims::js::trim(key).to_lowercase();
        if key.is_empty() {
            return None;
        }
        found.insert(key, read(value)?);
    }
    Some(Value::Object(found))
}

fn login(value: &Value) -> Option<Value> {
    let login = talia_prims::js::trim(value.as_str()?);
    (!login.is_empty()).then(|| login.into())
}

/// `hostAccountsFor`: the logins Settings choose for a repository, the most
/// specific rule first.
pub fn host_accounts_for(choice: &Value, repository: Option<&str>) -> Vec<String> {
    let key = repository.map(|r| r.trim().to_lowercase());
    let key = key.as_deref();
    let owner = key.and_then(|key| key.split('/').next());
    let pick = |table: &str, key: Option<&str>| {
        let key = key.filter(|key| !key.is_empty())?;
        choice.get(table)?.get(key)?.as_str().map(str::to_owned)
    };
    let mut chosen: Vec<String> = Vec::new();
    for account in [
        pick("repositories", key.filter(|key| key.contains('/'))),
        pick("owners", owner),
        choice
            .get("account")
            .and_then(Value::as_str)
            .map(str::to_owned),
    ]
    .into_iter()
    .flatten()
    {
        if !chosen.contains(&account) {
            chosen.push(account);
        }
    }
    chosen
}

/// A GitHub login, with the underscore enterprise-managed ones carry. Tokens
/// are longer.
fn is_login(text: &str) -> bool {
    let mut chars = text.chars();
    text.len() <= 39
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The process side: where and with what `gh` runs.
pub struct GhProcess {
    pub program: OsString,
    /// The environment of `gh` and of the environment tokens.
    pub env: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
}

enum GhFailure {
    Missing,
    Exit,
    Timeout(u64),
    Other,
}

type CacheSlot = Arc<tokio::sync::Mutex<Option<(i64, Result<Credential, CredentialError>)>>>;

pub(crate) struct Credentials {
    process: GhProcess,
    clock: Arc<dyn Clock>,
    settings: Arc<dyn HostSettings>,
    slots: Semaphore,
    cache: Mutex<HashMap<(String, Vec<String>), CacheSlot>>,
}

impl Credentials {
    pub(crate) fn new(
        process: GhProcess,
        clock: Arc<dyn Clock>,
        settings: Arc<dyn HostSettings>,
    ) -> Self {
        Self {
            process,
            clock,
            settings,
            slots: Semaphore::new(GH_CONCURRENCY),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn env(&self, name: &str) -> Option<String> {
        self.process
            .env
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| value.to_str().map(str::to_owned))
    }

    /// What Settings hold for `host` (`hosts[host]`), `Null` when nothing.
    fn choice(&self, host: &str) -> Value {
        let (settings, _) = self.settings.github();
        settings["hosts"][host].clone()
    }

    pub(super) fn settings(&self) -> &dyn HostSettings {
        self.settings.as_ref()
    }

    /// Whether an owner or repository rule of Settings picks the login for
    /// `repository`, which then outranks the app's sign-in.
    pub(super) async fn ruled(&self, host: &str, repository: Option<&str>) -> bool {
        let mut rules = self.choice(&normalize_host(host));
        if let Some(rules) = rules.as_object_mut() {
            rules.remove("account");
        }
        if host_accounts_for(&rules, repository).is_empty() {
            return false;
        }
        matches!(self.get(host, repository).await, Ok((_, true)))
    }

    /// The token saved in Settings for `host`, which outranks every other
    /// source.
    pub(crate) async fn saved(&self, host: &str) -> Result<Option<Credential>, CredentialError> {
        let host = normalize_host(host);
        if !is_github_host(&host) {
            return Err(CredentialError::NotSignedIn {
                host,
                account: None,
            });
        }
        let (settings, providers) = self.settings.github();
        if settings["enabled"] == Value::Bool(false)
            || settings["hosts"][&host]["enabled"] == Value::Bool(false)
        {
            return Err(CredentialError::HostDisabled { host });
        }
        let value = &settings["tokens"][&host];
        // A token that names a secret is asked of its provider, and one that
        // cannot be read never passes for a missing one.
        let token = if let Some(provider) = value.get("provider").and_then(Value::as_str) {
            let label = providers[provider]["label"].as_str().map(str::trim);
            let label = label.filter(|label| !label.is_empty()).unwrap_or(provider);
            let unresolved = || CredentialError::SecretUnresolved {
                provider: label.to_owned(),
            };
            let reference = secret_reference(value).ok_or_else(unresolved)?;
            let secrets = self.settings.secrets();
            let secret = read_secret(secrets.as_deref(), &reference).await;
            let secret = secret.map_err(|_| unresolved())?;
            talia_prims::js::trim(secret.reveal()).to_owned()
        } else {
            let token = value.as_str().map(talia_prims::js::trim);
            token.unwrap_or_default().to_owned()
        };
        Ok((!token.is_empty()).then(|| Credential::new(&host, token, Source::Settings, None)))
    }

    /// The token for a repository on `host`, given as `owner/name` or just its
    /// owner; without one the host's account. `true` with it when an owner or
    /// repository rule picked the login.
    pub(crate) async fn get(
        &self,
        host: &str,
        repository: Option<&str>,
    ) -> Result<(Credential, bool), CredentialError> {
        let host = normalize_host(host);
        if let Some(saved) = self.saved(&host).await? {
            return Ok((saved, false));
        }
        let choice = self.choice(&host);
        let accounts = host_accounts_for(&choice, repository);
        let credential = self.cached(&host, accounts).await?;
        let mut rules = choice.clone();
        if let Some(rules) = rules.as_object_mut() {
            rules.remove("account");
        }
        let ruled = credential.source == Source::Gh
            && credential
                .account
                .as_ref()
                .is_some_and(|account| host_accounts_for(&rules, repository).contains(account));
        Ok((credential, ruled))
    }

    /// The token an agent working on `repository` may be handed: that of the
    /// `gh` login Settings chose for it, while `gh` still holds it. A choice
    /// that cannot be kept is logged, or nobody can tell why the agent acts as
    /// somebody else.
    pub(crate) async fn for_agent(&self, host: &str, repository: &str) -> Option<Secret> {
        let host = normalize_host(host);
        let chosen = host_accounts_for(&self.choice(&host), Some(repository));
        if chosen.is_empty() {
            return None;
        }
        let refused = |reason: &str| {
            tracing::warn!(
                %host,
                repository,
                login = %chosen.join(", "),
                reason,
                "the agent was not given the GitHub login that Settings choose"
            );
        };
        // An Enterprise Server keeps `gh`'s own login of the host.
        if !is_github_dot_com(&host) {
            refused("gh reads GH_TOKEN for github.com and GHE.com only");
            return None;
        }
        let credential = match self.get(&host, Some(repository)).await {
            Ok((credential, _)) => credential,
            Err(error) => {
                refused(&error.to_string());
                return None;
            }
        };
        if credential.source != Source::Gh {
            refused("a saved token, one of the server's environment or the app's sign-in is used");
            return None;
        }
        let theirs = credential
            .account
            .as_ref()
            .is_some_and(|account| chosen.contains(account));
        if !theirs {
            refused("gh did not hand over a token of that login");
            return None;
        }
        Some(Secret::new(credential.token()))
    }

    pub(crate) fn invalidate(&self, host: &str) {
        let host = normalize_host(host);
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|(cached, _), _| *cached != host);
    }

    async fn cached(
        &self,
        host: &str,
        accounts: Vec<String>,
    ) -> Result<Credential, CredentialError> {
        let slot = {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if cache.len() >= CACHE_CAPACITY {
                cache.clear();
            }
            cache
                .entry((host.to_owned(), accounts.clone()))
                .or_default()
                .clone()
        };
        let mut held = slot.lock().await;
        if let Some((until, result)) = held.as_ref()
            && self.clock.now_millis() < *until
        {
            return result.clone();
        }
        let result = self.lookup(host, &accounts).await;
        // A timeout is remembered like a missing login: a `gh` that hangs once
        // hangs for the next reader too.
        let ttl = match &result {
            Ok(_) => TOKEN_TTL,
            Err(CredentialError::CliFailed { .. }) => 0,
            Err(_) => MISSING_TTL,
        };
        *held = Some((self.clock.now_millis() + ttl, result.clone()));
        result
    }

    async fn lookup(&self, host: &str, accounts: &[String]) -> Result<Credential, CredentialError> {
        if let Some(token) = environment_token(host, &|name| self.env(name)) {
            return Ok(Credential::new(host, token, Source::Env, None));
        }
        for account in accounts {
            match self.gh_token(host, Some(account)).await {
                Ok(token) => {
                    return Ok(Credential::new(
                        host,
                        token,
                        Source::Gh,
                        Some(account.clone()),
                    ));
                }
                Err(CredentialError::NotSignedIn { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        // A named lookup can stall on a locked keyring. Ask `gh` which login is
        // active first, and drop the label if it changes during the lookup.
        let login = self.active_account(host).await;
        let token = self.gh_token(host, None).await?;
        let account =
            (is_login(&login) && login != token && self.active_account(host).await == login)
                .then_some(login);
        Ok(Credential::new(host, token, Source::Gh, account))
    }

    async fn gh_token(&self, host: &str, account: Option<&str>) -> Result<String, CredentialError> {
        let mut args = vec!["auth", "token", "--hostname", host];
        if let Some(account) = account {
            args.extend(["--user", account]);
        }
        // Never let `gh` print the token into a debug log. It answers any host
        // but github.com with the enterprise variables, which would undo the
        // `GH_HOST` restriction above.
        let env = [
            ("GH_DEBUG", ""),
            ("GH_PROMPT_DISABLED", "1"),
            ("GH_ENTERPRISE_TOKEN", ""),
            ("GITHUB_ENTERPRISE_TOKEN", ""),
        ];
        let host = host.to_owned();
        let account = account.map(str::to_owned);
        match self.run(&args, &env, Duration::from_secs(10)).await {
            Ok(output) => {
                let token = talia_prims::js::trim(&output);
                if token.is_empty() {
                    Err(CredentialError::NotSignedIn { host, account })
                } else {
                    Ok(token.to_owned())
                }
            }
            Err(GhFailure::Missing) => Err(CredentialError::CliMissing { host }),
            // `gh` exits non-zero with "no oauth token" when it has no login.
            Err(GhFailure::Exit) => Err(CredentialError::NotSignedIn { host, account }),
            Err(GhFailure::Timeout(seconds)) => Err(CredentialError::CliTimeout { host, seconds }),
            Err(GhFailure::Other) => Err(CredentialError::CliFailed { host }),
        }
    }

    /// The login `gh` uses for `host` when none is asked for, read from its
    /// config without a request.
    async fn active_account(&self, host: &str) -> String {
        let env = [("GH_DEBUG", ""), ("GH_PROMPT_DISABLED", "1")];
        let args = ["config", "get", "user", "--host", host];
        match self.run(&args, &env, Duration::from_secs(3)).await {
            Ok(output) => talia_prims::js::trim(&output).to_owned(),
            Err(_) => String::new(),
        }
    }

    /// `gh config get http_unix_socket`: the socket `gh` itself sends its
    /// requests through, for one who set that.
    pub(crate) async fn unix_socket(&self) -> Option<PathBuf> {
        let env = [("GH_DEBUG", ""), ("GH_PROMPT_DISABLED", "1")];
        let args = ["config", "get", "http_unix_socket"];
        let output = self.run(&args, &env, Duration::from_secs(10)).await.ok()?;
        let path = talia_prims::js::trim(&output);
        (!path.is_empty()).then(|| PathBuf::from(path))
    }

    async fn run(
        &self,
        args: &[&str],
        env: &[(&str, &str)],
        limit: Duration,
    ) -> Result<String, GhFailure> {
        let Ok(_slot) = self.slots.acquire().await else {
            return Err(GhFailure::Other);
        };
        let mut command = Command::new(&self.process.program);
        command
            .args(args)
            .env_clear()
            .envs(self.process.env.iter().map(|(k, v)| (k, v)))
            .envs(env.iter().copied())
            .current_dir(&self.process.cwd)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        if self.no_session_bus() {
            command.env("DBUS_SESSION_BUS_ADDRESS", "disabled:");
        }
        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => GhFailure::Missing,
            _ => GhFailure::Other,
        })?;
        let mut stdout = child.stdout.take();
        let work = async {
            let mut output = Vec::new();
            if let Some(stdout) = stdout.as_mut() {
                stdout
                    .take(64 * 1024)
                    .read_to_end(&mut output)
                    .await
                    .map_err(|_| GhFailure::Other)?;
            }
            let status = child.wait().await.map_err(|_| GhFailure::Other)?;
            if status.success() {
                Ok(String::from_utf8_lossy(&output).into_owned())
            } else {
                Err(GhFailure::Exit)
            }
        };
        match talia_prims::timeout(self.clock.as_ref(), limit, work).await {
            Some(result) => result,
            None => Err(GhFailure::Timeout(limit.as_secs())),
        }
    }

    /// `gh` reads its keyring through a library that starts a `dbus-launch`
    /// daemon, which outlives it, when there is no session bus to find. Then the
    /// bus is turned off and the keyring read fails instead.
    fn no_session_bus(&self) -> bool {
        const PREFIX: &str = "DBUS_SESSION_BUS_ADDRESS=";
        if cfg!(target_os = "macos")
            || self
                .env("DBUS_SESSION_BUS_ADDRESS")
                .is_some_and(|address| !address.is_empty() && address != "autolaunch:")
        {
            return false;
        }
        let runtime = format!("/run/user/{}", rustix::process::getuid().as_raw());
        if std::path::Path::new(&format!("{runtime}/bus")).exists() {
            return false;
        }
        let session =
            std::fs::read_to_string(format!("{runtime}/dbus-session")).unwrap_or_default();
        !session.starts_with(PREFIX) || session.trim_end_matches(['\n', '\r']).len() == PREFIX.len()
    }
}
