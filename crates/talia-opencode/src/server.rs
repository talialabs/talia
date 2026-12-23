//! A server to speak to: the configured one, or one talia starts
//! (`connectToOpenCodeServer`, `startOpenCodeServerProcess`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;
use talia_prims::{Clock, js, timeout};

use crate::client::{Client, Http};
use crate::ledger::Ledger;
use crate::process::{self, Env, Serving};
use crate::v2::api::Api;

const START_TIMEOUT: Duration = Duration::from_secs(30);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(5);
/// Another process may hold OpenCode's database for a moment.
const BUSY_RETRIES: usize = 3;
const BUSY_PAUSE: Duration = Duration::from_millis(250);

/// `resolveProviderProbeTimeoutMs`: the variable only ever extends a wait.
pub(crate) fn probe_timeout(default: Duration, env: &Env) -> Duration {
    let configured = env
        .get(std::ffi::OsStr::new("T3CODE_OPENCODE_PROBE_TIMEOUT_MS"))
        .and_then(|value| value.to_str())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|millis| *millis <= 2_147_483_647)
        .map(Duration::from_millis);
    configured.filter(|it| *it > default).unwrap_or(default)
}

/// `verifyOpenCodeServerVersion`.
pub(crate) async fn verify(
    client: &Client,
    env: &Env,
    clock: &dyn Clock,
) -> Result<String, String> {
    let limit = probe_timeout(HEALTH_TIMEOUT, env);
    let health = timeout(clock, limit, client.get("/global/health")).await;
    let health = health
        .ok_or("Timed out while checking the OpenCode server version.")?
        .map_err(|error| error.message)?;
    let version = health["version"]
        .as_str()
        .filter(|_| health["healthy"] == true)
        .ok_or("OpenCode server returned an invalid health response.")?;
    regex!(
        SEMVER,
        r"^v?[0-9]+\.[0-9]+(\.[0-9]+)?(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$"
    );
    if !SEMVER.is_match(js::trim(version)) {
        return Err("OpenCode server returned an invalid version.".to_owned());
    }
    Ok(version.to_owned())
}

/// Which OpenCode a server is started as.
#[derive(Clone)]
pub(crate) enum Generation {
    First,
    /// `precompute_off`: OpenCode 2.3.1 and later compacts ahead of time by
    /// itself unless told not to, which the switch of the settings decides.
    Second {
        precompute_off: Arc<dyn Fn() -> bool + Send + Sync>,
    },
}

/// Everything it takes to start a server for one instance.
#[derive(Clone)]
pub(crate) struct Launch {
    pub program: String,
    pub env: Env,
    /// The configured one, empty for none.
    pub password: String,
    pub http: Http,
    pub clock: Arc<dyn Clock>,
    pub ledger: Arc<Ledger>,
    pub generation: Generation,
}

/// `serverEnvironment` of OpenCode 2: the configuration with its own
/// compaction ahead of time turned off. Configuration that is not understood is
/// left as it is.
fn without_precompute(config: &str) -> Option<String> {
    let mut config: Value = talia_json::parse_lenient(config).ok()?;
    let fields = config.as_object_mut()?;
    let compaction = fields
        .entry("compaction")
        .or_insert_with(|| Value::Object(Default::default()));
    compaction
        .as_object_mut()?
        .insert("background".to_owned(), false.into());
    Some(talia_json::stringify(&config))
}

fn random_password() -> Result<String, String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// A server talia started.
pub(crate) struct Owned {
    pub serving: Serving,
    pub password: String,
    pub version: String,
    recorded: Option<PathBuf>,
}

impl Owned {
    /// Ends the server, then forgets it.
    pub async fn close(&self, launch: &Launch) {
        self.serving.close(&*launch.clock).await;
        if let Some(recorded) = &self.recorded {
            launch.ledger.forget(recorded).await;
        }
    }
}

fn free_port() -> std::io::Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port())
}

impl Launch {
    fn password(&self) -> Result<String, String> {
        if !self.password.is_empty() {
            return Ok(self.password.clone());
        }
        let inherited = self
            .env
            .get(std::ffi::OsStr::new("OPENCODE_SERVER_PASSWORD"))
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty());
        if let Some(inherited) = inherited {
            return Ok(inherited.to_owned());
        }
        random_password()
    }

    /// Starts `opencode serve` and waits until it answers. The error is
    /// upstream's `detail`.
    pub async fn start(&self, folder: &str) -> Result<Owned, String> {
        for _ in 0..BUSY_RETRIES {
            match self.attempt(folder).await {
                Err((_, true)) => self.clock.sleep(BUSY_PAUSE).await,
                result => return result.map_err(|(detail, _)| detail),
            }
        }
        self.attempt(folder).await.map_err(|(detail, _)| detail)
    }

    async fn attempt(&self, folder: &str) -> Result<Owned, (String, bool)> {
        let failed = |detail: String| (detail, false);
        let port = free_port()
            .map_err(|error| failed(format!("Failed to find available port: {error}")))?;
        let args = vec![
            "serve".to_owned(),
            "--hostname=127.0.0.1".to_owned(),
            format!("--port={port}"),
        ];
        let mut env = self.env.clone();
        let password = match &self.generation {
            Generation::First => {
                let password = self.password().map_err(failed)?;
                env.insert("OPENCODE_SERVER_PASSWORD".into(), password.clone().into());
                password
            }
            // OpenCode 2 reads another variable, which outranks the first
            // generation's, and prints a password of its own when it has none.
            Generation::Second { precompute_off } => {
                let password = random_password().map_err(failed)?;
                env.insert("OPENCODE_PASSWORD".into(), password.clone().into());
                let unused = random_password().map_err(failed)?;
                env.insert("OPENCODE_SERVER_PASSWORD".into(), unused.into());
                let config = env.get(std::ffi::OsStr::new("OPENCODE_CONFIG_CONTENT"));
                let config = config.map_or(Some("{}"), |value| value.to_str());
                if precompute_off()
                    && let Some(config) = config.and_then(without_precompute)
                {
                    env.insert("OPENCODE_CONFIG_CONTENT".into(), config.into());
                }
                password
            }
        };
        env.entry("OPENCODE_CONFIG_CONTENT".into())
            .or_insert_with(|| "{}".into());
        let starting = process::spawn(&self.program, &args, &env)
            .map_err(|error| (error.detail, error.busy))?;
        let recorded = self.ledger.track(starting.pid, port, &args).await;
        let limit = probe_timeout(START_TIMEOUT, &self.env);
        let serving = match starting.listening(&*self.clock, limit).await {
            Ok(serving) => serving,
            Err(error) => {
                if let Some(recorded) = &recorded {
                    self.ledger.forget(recorded).await;
                }
                return Err((error.detail, error.busy));
            }
        };
        let verified = match &self.generation {
            Generation::First => {
                let client = Client::new(self.http.clone(), &serving.url, &password, folder);
                verify(&client, &self.env, &*self.clock).await
            }
            Generation::Second { .. } => {
                let clock = Arc::clone(&self.clock);
                let api = Api::new(self.http.clone(), &serving.url, &password, clock);
                let limit = probe_timeout(HEALTH_TIMEOUT, &self.env);
                api.version(limit).await.map_err(|error| error.to_string())
            }
        };
        let mut owned = Owned {
            serving,
            password,
            version: String::new(),
            recorded,
        };
        match verified {
            Ok(version) => {
                owned.version = version;
                Ok(owned)
            }
            Err(detail) => {
                owned.close(self).await;
                Err(failed(detail))
            }
        }
    }
}
