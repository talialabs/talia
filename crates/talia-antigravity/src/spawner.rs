//! Starts `agy` so that nothing it starts outlives it.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use talia_claude_cli::error::Error;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::{Connection, ExitStatus, ProcessControl};
use talia_claude_cli::{Command, ProcessSpawner, Spawner};
use talia_prims::UuidSource;

use crate::managed::{Lease, Runtimes};

/// Holds the release of a managed program for as long as it runs, so that the
/// runtime is not removed under it.
pub struct Leasing {
    pub inner: Arc<dyn Spawner>,
    pub runtimes: Arc<Runtimes>,
}

struct Leased {
    control: Arc<dyn ProcessControl>,
    lease: Mutex<Option<Lease>>,
}

#[async_trait]
impl ProcessControl for Leased {
    fn pid(&self) -> Option<u32> {
        self.control.pid()
    }

    fn terminate(&self) {
        self.control.terminate();
    }

    fn kill(&self) {
        self.control.kill();
    }

    async fn wait(&self) -> ExitStatus {
        let status = self.control.wait().await;
        *self.lease.lock().unwrap_or_else(PoisonError::into_inner) = None;
        status
    }

    fn gone(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        self.control.gone()
    }

    async fn stderr_tail(&self) -> String {
        self.control.stderr_tail().await
    }
}

impl Spawner for Leasing {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        // Taken first: a removal in between would run into the missing program.
        // In a scope the program is among the arguments of what starts it.
        let lease = std::iter::once(&command.program)
            .chain(&command.args)
            .find_map(|word| self.runtimes.lease(Path::new(word)));
        let connection = self.inner.spawn(command, stderr)?;
        Ok(match lease {
            Some(lease) => Connection {
                control: Arc::new(Leased {
                    control: connection.control,
                    lease: Mutex::new(Some(lease)),
                }),
                ..connection
            },
            None => connection,
        })
    }
}

/// Gives every launch a mark of its own, which the process and all that it
/// starts inherit. Ending the process group does not reach a command or an MCP
/// server in a group of its own; what carries the mark is ended with `agy`.
/// Such a survivor that holds the agent's output would keep its thread waiting.
pub struct Marked(pub Arc<dyn UuidSource>);

impl Spawner for Marked {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let spawner = ProcessSpawner {
            marker: Some(self.0.v4()),
            ..ProcessSpawner::default()
        };
        spawner.spawn(command, stderr)
    }
}
