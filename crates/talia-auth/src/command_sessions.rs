//! The sessions of this program's own commands (`talia thread …`,
//! `talia project …`, `talia pair`, …), as upstream's `cli/thread.ts` and `cli/runningServer.ts`
//! make them: written into the database beside the running server, and ended
//! when the command is over.
//!
//! **What this gives access to.** A session is made only by who can read the
//! signing key in `<state_dir>/secrets` (0700) and write the database next to
//! it: the data's owner, who could write any session into it anyway. Nothing
//! here listens, and nothing a client of the server can reach makes one.

use std::sync::Arc;

use talia_app::ServerOptions;
use talia_contracts::{AuthEnvironmentScope as Scope, AuthMcpClientAccess as Access, RuntimeMode};
use talia_kernel::Env;
use talia_prims::{DateTimeUtc, Random};
use talia_store::{StateDir, Store};

use crate::core::AGENT_SUBJECT;
use crate::error::AuthError;
use crate::rows::{Client, DeviceType};
use crate::service::Auth;
use crate::{feature, links, scopes};

/// A client session that only lives to the end of its command
/// (`SESSION_TTL` of `cli/runningServer.ts`); ending it may never run.
const CLIENT_LIFETIME: i64 = 2 * 60 * 1000;
/// Upstream's subject of those (`issueSession`).
const CLIENT_SUBJECT: &str = "cli";

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("there is no signing key in {0}: has a server ever run with this data?")]
    NoKey(String),
    #[error("the signing key {0} cannot be read: {1}")]
    UnreadKey(String, std::io::Error),
    #[error(transparent)]
    Store(#[from] talia_store::Error),
    #[error("{0}")]
    Auth(String),
}

impl From<AuthError> for CommandError {
    fn from(error: AuthError) -> Self {
        Self::Auth(error.to_string())
    }
}

/// `AuthStandardClientScopes`, what upstream's `project` commands ask for.
pub fn standard_client_scopes() -> Vec<Scope> {
    scopes::standard()
}

/// `AuthAdministrativeClientScopes`, what upstream's desktop app has at its own server.
pub fn administrative_client_scopes() -> Vec<Scope> {
    scopes::administrative()
}

/// A session just made. No `Debug`: it holds the token.
pub struct CommandSession {
    pub id: String,
    pub token: String,
}

/// Makes and ends them, on a connection of its own.
pub struct CommandSessions(pub(crate) Auth);

impl CommandSessions {
    /// Nothing is made or repaired: the database and the key are a server's,
    /// and only read here.
    pub async fn open(
        env: Env,
        random: Arc<dyn Random>,
        options: &ServerOptions,
    ) -> Result<Self, CommandError> {
        let path = options.state_dir.join("secrets/server-signing-key.bin");
        let key = match std::fs::read(&path) {
            Ok(key) => key,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(CommandError::UnreadKey(path.display().to_string(), error));
            }
        };
        if key.is_empty() {
            return Err(CommandError::NoKey(path.display().to_string()));
        }
        let store = Store::beside(StateDir::new(&options.state_dir)).await?;
        // No cookie is made here, so the environment's id is not needed.
        let core = feature::core(env, random, options, feature::Setup::default(), "", &key)
            .map_err(|error| CommandError::Auth(error.to_string()))?;
        Ok(Self(Auth {
            store,
            core: Arc::new(core),
        }))
    }

    async fn issue(
        &self,
        label: &str,
        subject: &'static str,
        scopes: Vec<Scope>,
        ceiling: Option<RuntimeMode>,
        lifetime: Option<i64>,
    ) -> Result<CommandSession, CommandError> {
        let client = Client {
            label: Some(label.to_owned()),
            device_type: DeviceType::Bot,
            ..Client::default()
        };
        let (id, issued) = self
            .0
            .write(move |core, tx| {
                core.issue_bearer(tx, subject, scopes, client, ceiling, lifetime)
            })
            .await?;
        Ok(CommandSession {
            id,
            token: issued.token,
        })
    }

    /// For `/mcp`, with all a client of it can be given: the command acts as
    /// the machine's owner. New threads still start in the project's default
    /// mode, never at this ceiling by default.
    pub async fn agent(&self, label: &str) -> Result<CommandSession, CommandError> {
        let scopes = links::scopes_of(Access::FullAccess);
        let ceiling = Some(RuntimeMode::FullAccess);
        self.issue(label, AGENT_SUBJECT, scopes, ceiling, None)
            .await
    }

    /// For the HTTP API (`serverClient` of `cli/runningServer.ts`): a session
    /// of two minutes with just `scopes`, which the command names.
    pub async fn client(
        &self,
        label: &str,
        scopes: &[Scope],
    ) -> Result<CommandSession, CommandError> {
        let lifetime = Some(CLIENT_LIFETIME);
        self.issue(label, CLIENT_SUBJECT, scopes.to_vec(), None, lifetime)
            .await
    }

    /// The devices that are let in although the account service of Talia Connect is out, and until
    /// when each is at most.
    pub async fn without_connect(&self) -> Result<Vec<(String, DateTimeUtc)>, CommandError> {
        Ok(self.0.read(|core, conn| core.outlasting(conn)).await?)
    }

    pub async fn end(&self, id: String) -> Result<(), CommandError> {
        self.0
            .write(move |core, tx| core.end_session(tx, &id))
            .await?;
        Ok(())
    }
}
