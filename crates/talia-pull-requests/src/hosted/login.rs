//! The logins of `GitCafe` and TanStack Source (`GitCafeCredentials.ts`,
//! `TanStackSourceCredentials.ts`): which token a request to either carries.
//! A token saved in Settings, else the host's variable, else what its CLI
//! holds. Only the hosts themselves are ever asked about here, so a remote or
//! link cannot draw a token out.
//!
//! What an error says is made here from the host and the account's name; what a
//! CLI printed goes nowhere.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use talia_kernel::{SecretReader, read_secret, secret_reference};
use talia_prims::Clock;
use talia_prims::js::trim;

use super::cli::{Call, Failure, Tools};
use super::forge::{Forge, Reason};
use super::token::Token;
use crate::github::decoded_settings;

const TOKEN_TTL: i64 = 5 * 60_000;
const MISSING_TTL: i64 = 10_000;
const TIMEOUT: Duration = Duration::from_secs(10);
/// A token is a line; a CLI that says more is cut.
const MAX_OUTPUT: usize = 64 * 1024;

/// What Settings say of a host's logins.
pub trait LoginSettings: Send + Sync + 'static {
    /// `sourceControlHosts.<kind>`, with the secrets it holds filled in, and
    /// `secretProviders`. `Null` when there are none.
    fn host(&self, kind: &str) -> (Value, Value);

    /// What reads a saved token that names a secret.
    fn secrets(&self) -> Option<Arc<dyn SecretReader>> {
        None
    }
}

#[derive(Clone)]
pub(crate) struct Login {
    pub token: Token,
    /// The account of the CLI that was asked for.
    account: Option<String>,
    /// Saved in Settings, so never cached here.
    saved: bool,
}

/// Why a host has no login.
#[derive(Clone, Debug)]
pub(crate) struct LoginError {
    pub reason: Reason,
    pub message: String,
    /// The CLI may answer the next time it is asked.
    passing: bool,
}

impl LoginError {
    fn new(reason: Reason, message: String) -> Self {
        Self {
            reason,
            message,
            passing: false,
        }
    }

    fn passing(message: String) -> Self {
        Self {
            reason: Reason::Failed,
            message,
            passing: true,
        }
    }
}

fn missing_cli(forge: Forge, host: &str) -> LoginError {
    LoginError::new(
        Reason::MissingTool,
        match forge {
            Forge::GitCafe => format!(
                "No GitCafe credential for {host}: set CAFE_TOKEN, or install the GitCafe CLI \
                 and run `cafe auth login`."
            ),
            Forge::TanStackSource => format!(
                "No TanStack Source credential for {host}: save a token in Settings, set \
                 SRC_TOKEN, or install the src CLI and run `src auth login --web`."
            ),
        },
    )
}

fn signed_out(forge: Forge, host: &str, account: Option<&str>) -> LoginError {
    let login = format!("`src auth login --web --hostname {host}`");
    LoginError::new(
        Reason::Unauthenticated,
        match (forge, account) {
            (Forge::GitCafe, _) => format!(
                "No GitCafe credential for {host}: run `cafe auth login --host https://{host}/api`."
            ),
            (Forge::TanStackSource, None) => {
                format!("No TanStack Source credential for {host}: run {login}.")
            }
            (Forge::TanStackSource, Some(account)) => format!(
                "No TanStack Source credential for {account} on {host}: run {login} for that \
                 account or pick another in Settings → Source control & issues."
            ),
        },
    )
}

/// The name a person knows the CLI's product by, and the CLI's own.
fn named(forge: Forge) -> (&'static str, &'static str) {
    match forge {
        Forge::GitCafe => ("GitCafe", "cafe"),
        Forge::TanStackSource => ("src", "src"),
    }
}

/// `cafe`'s credential helper answers `password=<token>` among its lines.
fn password(output: &str) -> Option<&str> {
    let mut lines = output
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line));
    let line = lines.find_map(|line| line.strip_prefix("password="))?;
    Some(trim(line)).filter(|token| !token.is_empty())
}

/// The host a `CAFE_HOST` names, written as an address or without its scheme.
fn cafe_host(configured: &str) -> Option<String> {
    let address = match configured.contains("://") {
        true => configured.to_owned(),
        false => format!("https://{configured}"),
    };
    let url = url::Url::parse(&address).ok()?;
    let host = url.host_str()?.to_lowercase();
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    })
}

type Key = (Forge, String, Option<String>);
/// When it stops holding, and what was found.
type Held = Option<(i64, Result<Login, LoginError>)>;

/// One host and account's login.
#[derive(Default)]
struct Slot {
    /// Lookups finished: who waited through one takes its answer.
    answered: AtomicU64,
    held: tokio::sync::Mutex<Held>,
}

pub struct Logins {
    tools: Arc<dyn Tools>,
    settings: Arc<dyn LoginSettings>,
    clock: Arc<dyn Clock>,
    /// The server's folder, where the CLIs run.
    cwd: String,
    held: Mutex<HashMap<Key, Arc<Slot>>>,
}

impl Logins {
    #[must_use]
    pub fn new(
        tools: Arc<dyn Tools>,
        settings: Arc<dyn LoginSettings>,
        clock: Arc<dyn Clock>,
        cwd: String,
    ) -> Self {
        Self {
            tools,
            settings,
            clock,
            cwd,
            held: Mutex::default(),
        }
    }

    /// The login for `host`, one of the forge's own.
    pub(crate) async fn get(&self, forge: Forge, host: &str) -> Result<Login, LoginError> {
        let (settings, providers) = self.settings.host(forge.kind());
        // Host names are compared trimmed and lowercased.
        let settings = decoded_settings(&settings);
        let (saved, account) = match forge {
            // The one token a person can save is for the public host.
            Forge::GitCafe => ((host == "git.cafe").then(|| &settings["token"]), None),
            Forge::TanStackSource => {
                let choice = &settings["hosts"][host];
                if choice["enabled"] == Value::Bool(false) {
                    return Err(LoginError::new(
                        Reason::Unauthenticated,
                        format!(
                            "TanStack Source host {host} is turned off in Settings → Source \
                             control & issues."
                        ),
                    ));
                }
                let account = choice["account"].as_str().map(trim);
                let account = account.filter(|account| !account.is_empty());
                (Some(&settings["tokens"][host]), account.map(str::to_owned))
            }
        };
        if let Some(saved) = saved
            && let Some(token) = self.saved(saved, &providers).await?
        {
            return Ok(Login {
                token,
                account: None,
                saved: true,
            });
        }
        let key = (forge, host.to_owned(), account.clone());
        let slot = {
            let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(held.entry(key).or_default())
        };
        let seen = slot.answered.load(Ordering::SeqCst);
        let mut held = slot.held.lock().await;
        // What was looked up while this caller waited is its answer too, also
        // a failure that is not kept: a CLI that hangs is waited for once.
        if let Some((until, found)) = held.as_ref()
            && (slot.answered.load(Ordering::SeqCst) != seen || self.clock.now_millis() < *until)
        {
            return found.clone();
        }
        let found = self.look_up(forge, host, account.as_deref()).await;
        let ttl = match &found {
            Ok(_) => TOKEN_TTL,
            Err(error) if error.passing => 0,
            Err(_) => MISSING_TTL,
        };
        *held = Some((self.clock.now_millis().saturating_add(ttl), found.clone()));
        slot.answered.fetch_add(1, Ordering::SeqCst);
        found
    }

    /// A saved token, or `None` when there is none. One that names a secret
    /// which could not be read is an error, not a reason to use another login.
    pub(crate) async fn saved(
        &self,
        saved: &Value,
        providers: &Value,
    ) -> Result<Option<Token>, LoginError> {
        if let Some(provider) = saved.get("provider").and_then(Value::as_str) {
            let unresolved = || {
                let label = providers[provider]["label"].as_str().map(trim);
                let label = label.filter(|label| !label.is_empty()).unwrap_or(provider);
                LoginError::new(
                    Reason::Unauthenticated,
                    format!(
                        "Could not read the credential from the secret provider \"{label}\". \
                         Unlock or fix it in Settings, then try again."
                    ),
                )
            };
            let reference = secret_reference(saved).ok_or_else(unresolved)?;
            let secrets = self.settings.secrets();
            let secret = read_secret(secrets.as_deref(), &reference).await;
            let secret = secret.map_err(|_| unresolved())?;
            let token = trim(secret.reveal());
            return Ok((!token.is_empty()).then(|| Token::new(token)));
        }
        let token = saved.as_str().map(trim);
        Ok(token.filter(|token| !token.is_empty()).map(Token::new))
    }

    /// What Settings say of the hosts.
    pub(crate) fn settings(&self) -> &dyn LoginSettings {
        self.settings.as_ref()
    }

    pub(crate) fn now(&self) -> i64 {
        self.clock.now_millis()
    }

    /// Forgets a login a host refused: its source may hold a newer token.
    pub(crate) fn invalidate(&self, forge: Forge, host: &str, login: &Login) {
        if login.saved {
            return;
        }
        let key = (forge, host.to_owned(), login.account.clone());
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.remove(&key);
    }

    async fn look_up(
        &self,
        forge: Forge,
        host: &str,
        account: Option<&str>,
    ) -> Result<Login, LoginError> {
        let token = match self.environment(forge, host) {
            Some(token) => token,
            None => match self.cli(forge, host, account).await {
                // An account that is not signed in falls back to the CLI's own.
                Err(error) if account.is_some() && error.reason == Reason::Unauthenticated => {
                    self.cli(forge, host, None).await?
                }
                found => found?,
            },
        };
        Ok(Login {
            token,
            account: account.map(str::to_owned),
            saved: false,
        })
    }

    /// A variable's token is only for the host its CLI would send it to.
    fn environment(&self, forge: Forge, host: &str) -> Option<Token> {
        let set = |name| {
            let value = self.tools.env(name)?;
            Some(trim(&value).to_owned()).filter(|value| !value.is_empty())
        };
        let (token, configured) = match forge {
            Forge::GitCafe => (
                "CAFE_TOKEN",
                match set("CAFE_HOST") {
                    Some(configured) => cafe_host(&configured)?,
                    None => "git.cafe".to_owned(),
                },
            ),
            Forge::TanStackSource => (
                "SRC_TOKEN",
                set("SRC_HOST").map_or_else(
                    || "source.tanstack.com".to_owned(),
                    |configured| configured.to_lowercase(),
                ),
            ),
        };
        (configured == host).then(|| set(token))?.map(Token::new)
    }

    async fn cli(
        &self,
        forge: Forge,
        host: &str,
        account: Option<&str>,
    ) -> Result<Token, LoginError> {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        let (args, env, stdin): (Vec<String>, _, _) = match forge {
            // `cafe` prints no token on request; its credential helper keeps
            // it out of the arguments.
            Forge::GitCafe => (
                words(&[
                    "auth",
                    "http",
                    "credential",
                    "--host",
                    &format!("https://{host}/api"),
                    "get",
                ]),
                // `cafe` hands an inherited `CAFE_TOKEN` out for any host;
                // where it is for this one it was read before.
                vec![
                    ("CAFE_TOKEN", String::new()),
                    ("CAFE_NO_UPDATE_CHECK", "1".to_owned()),
                ],
                Some(format!("protocol=https\nhost={host}\n\n")),
            ),
            Forge::TanStackSource => {
                let mut args: Vec<String> = words(&["auth", "token", "--hostname", host]);
                if let Some(account) = account {
                    args.extend(["--user".to_owned(), account.to_owned()]);
                }
                // An inherited `SRC_TOKEN` would answer in place of the login
                // asked for; it was read before this.
                let env = vec![
                    ("SRC_TOKEN", String::new()),
                    ("SRC_NO_TELEMETRY", "1".to_owned()),
                ];
                (args, env, None)
            }
        };
        let (product, program) = named(forge);
        let ran = self.tools.run(Call {
            program,
            args,
            cwd: self.cwd.clone(),
            env,
            stdin,
            timeout: TIMEOUT,
            max_output: MAX_OUTPUT,
        });
        let output = ran.await.map_err(|failure| match failure {
            Failure::Missing => missing_cli(forge, host),
            Failure::Exit { .. } => signed_out(forge, host, account),
            Failure::TimedOut => LoginError::passing(format!(
                "The {product} CLI did not hand over a credential for {host} within {} seconds. \
                 The server may be overloaded; try again.",
                TIMEOUT.as_secs()
            )),
            Failure::Broken => LoginError::passing(format!(
                "The {product} CLI could not hand over a credential for {host}. Check \
                 `{program} auth status` on the server."
            )),
        })?;
        let token = match forge {
            Forge::GitCafe => password(&output.stdout),
            Forge::TanStackSource => Some(trim(&output.stdout)).filter(|token| !token.is_empty()),
        };
        let token = token.ok_or_else(|| signed_out(forge, host, account))?;
        Ok(Token::new(token))
    }
}
