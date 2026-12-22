//! Starts `agy` so that nothing it starts outlives it.

use std::sync::Arc;

use talia_claude_cli::error::Error;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::Connection;
use talia_claude_cli::{Command, ProcessSpawner, Spawner};
use talia_prims::UuidSource;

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
