//! The one OpenCode 2 server of an instance (`OpenCode2Server.ts`): the
//! configured one, or one talia starts and everything of the instance shares.
//! A configured server is only spoken to: talia never stops or restarts it.

use std::sync::OnceLock;
use std::time::Duration;

use tokio::sync::Mutex;

use super::api::Api;
use crate::owner::{Lease, Owner};
use crate::process::Env;
use crate::server::probe_timeout;

/// `INFO_TIMEOUT_MS`
const INFO_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Server {
    kind: Kind,
    /// Told of each server newly verified.
    verified: OnceLock<Told>,
    /// The server talia started that was told of last.
    announced: std::sync::Mutex<String>,
}

type Told = Box<dyn Fn(&Api, bool) + Send + Sync>;

pub(crate) enum Kind {
    Configured {
        api: Api,
        /// Its information showed an OpenCode 2; kept until [`Server::forget`].
        verified: Mutex<bool>,
    },
    Owned(Owner),
}

/// A server in use. One talia started stays up while this is held.
pub(crate) struct Connection {
    pub api: Api,
    /// Not talia's to stop.
    pub external: bool,
    lease: Option<Lease>,
}

impl Connection {
    /// Resolves when the process of a server talia started ends. `None` for a
    /// configured one, whose end nobody tells talia.
    pub fn exit(&self) -> Option<impl Future<Output = ()> + Send + use<>> {
        let exit = self.lease.as_ref()?.server.serving.exit();
        Some(async move {
            exit.await;
        })
    }
}

impl Server {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            verified: OnceLock::new(),
            announced: Default::default(),
        }
    }

    /// `connections`: `told` hears of each server that is newly verified, with
    /// whether it is the configured one.
    pub fn on_verified(&self, told: impl Fn(&Api, bool) + Send + Sync + 'static) {
        let _ = self.verified.set(Box::new(told));
    }

    fn tell(&self, api: &Api, external: bool) {
        if let Some(told) = self.verified.get() {
            told(api, external);
        }
    }

    /// The server, started for `folder` when talia has to and none runs. The
    /// error is upstream's `detail`.
    pub async fn connect(&self, folder: &str, env: &Env) -> Result<Connection, String> {
        match &self.kind {
            Kind::Configured { api, verified } => {
                let mut verified = verified.lock().await;
                if !*verified {
                    let limit = probe_timeout(INFO_TIMEOUT, env);
                    let read = api.version(limit).await;
                    read.map_err(|error| error.to_string())?;
                    *verified = true;
                    self.tell(api, true);
                }
                Ok(Connection {
                    api: api.clone(),
                    external: true,
                    lease: None,
                })
            }
            Kind::Owned(owner) => {
                let lease = owner.borrow(folder).await?;
                let launch = &owner.launch;
                let api = Api::new(
                    launch.http.clone(),
                    &lease.server.serving.url,
                    &lease.server.password,
                    std::sync::Arc::clone(&launch.clock),
                );
                let which = format!("{} {}", lease.server.serving.url, lease.server.password);
                let new = {
                    let mut announced = self.announced.lock();
                    let announced = announced.as_mut().unwrap_or_else(|it| it.get_mut());
                    let new = **announced != which;
                    **announced = which;
                    new
                };
                if new {
                    self.tell(&api, false);
                }
                Ok(Connection {
                    api,
                    external: false,
                    lease: Some(lease),
                })
            }
        }
    }

    /// Whether to connect would start no server.
    pub fn is_running(&self) -> bool {
        match &self.kind {
            Kind::Configured { .. } => true,
            Kind::Owned(owner) => owner.is_running(),
        }
    }

    /// The configured server is asked what it is again the next time: it may
    /// have been updated.
    pub async fn forget(&self) {
        if let Kind::Configured { verified, .. } = &self.kind {
            *verified.lock().await = false;
        }
    }

    /// Ends the server talia started, for good.
    pub async fn shut_down(&self) {
        if let Kind::Owned(owner) = &self.kind {
            owner.shut_down().await;
        }
    }
}
