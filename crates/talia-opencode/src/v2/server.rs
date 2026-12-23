//! The one OpenCode 2 server of an instance (`OpenCode2Server.ts`): the
//! configured one, or one talia starts and everything of the instance shares.
//! A configured server is only spoken to: talia never stops or restarts it.

use std::time::Duration;

use tokio::sync::Mutex;

use super::api::Api;
use crate::owner::{Lease, Owner};
use crate::process::Env;
use crate::server::probe_timeout;

/// `INFO_TIMEOUT_MS`
const INFO_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) enum Server {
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
    _lease: Option<Lease>,
}

impl Server {
    /// The server, started for `folder` when talia has to and none runs. The
    /// error is upstream's `detail`.
    pub async fn connect(&self, folder: &str, env: &Env) -> Result<Connection, String> {
        match self {
            Self::Configured { api, verified } => {
                let mut verified = verified.lock().await;
                if !*verified {
                    let limit = probe_timeout(INFO_TIMEOUT, env);
                    let read = api.version(limit).await;
                    read.map_err(|error| error.to_string())?;
                    *verified = true;
                }
                Ok(Connection {
                    api: api.clone(),
                    external: true,
                    _lease: None,
                })
            }
            Self::Owned(owner) => {
                let lease = owner.borrow(folder).await?;
                let launch = &owner.launch;
                let api = Api::new(
                    launch.http.clone(),
                    &lease.server.serving.url,
                    &lease.server.password,
                    std::sync::Arc::clone(&launch.clock),
                );
                Ok(Connection {
                    api,
                    external: false,
                    _lease: Some(lease),
                })
            }
        }
    }

    /// Whether to connect would start no server.
    pub fn is_running(&self) -> bool {
        match self {
            Self::Configured { .. } => true,
            Self::Owned(owner) => owner.is_running(),
        }
    }

    /// The configured server is asked what it is again the next time: it may
    /// have been updated.
    pub async fn forget(&self) {
        if let Self::Configured { verified, .. } = self {
            *verified.lock().await = false;
        }
    }

    /// Ends the server talia started, for good.
    pub async fn shut_down(&self) {
        if let Self::Owned(owner) = self {
            owner.shut_down().await;
        }
    }
}
