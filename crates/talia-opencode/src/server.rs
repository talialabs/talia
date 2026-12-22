//! A server to speak to: the configured one, or one talia starts
//! (`connectToOpenCodeServer`, `startOpenCodeServerProcess`).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use talia_prims::{Clock, js, timeout};

use crate::client::{Client, Http};
use crate::ledger::Ledger;
use crate::process::{self, Env, Serving};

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
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
        Ok(URL_SAFE_NO_PAD.encode(bytes))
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
        let password = self.password().map_err(failed)?;
        let mut env = self.env.clone();
        env.insert("OPENCODE_SERVER_PASSWORD".into(), password.clone().into());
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
        let client = Client::new(self.http.clone(), &serving.url, &password, folder);
        let verified = verify(&client, &self.env, &*self.clock).await;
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
