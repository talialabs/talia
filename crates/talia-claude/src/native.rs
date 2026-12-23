//! The native provider log of an agent that is spoken to over its standard
//! streams, a JSON message a line.

use std::sync::Arc;

use talia_claude_cli::transport::Connection;
use talia_claude_cli::{Command, Error, Spawner, StderrHandler};
use talia_provider::NativeLog;

/// `connection`, with what goes both ways recorded in `log`.
#[must_use]
pub fn recorded(mut connection: Connection, log: &NativeLog, protocol: &'static str) -> Connection {
    connection.stdin = log.writer(protocol, connection.stdin);
    connection.stdout = log.reader(protocol, connection.stdout);
    connection
}

/// The CLI's spawner, recorded as upstream names what the SDK is asked.
pub(crate) struct Recorded<'a> {
    pub spawner: &'a dyn Spawner,
    pub log: &'a NativeLog,
}

impl Spawner for Recorded<'_> {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        self.log.environment(&command.env);
        let connection = self.spawner.spawn(command, stderr)?;
        Ok(recorded(connection, self.log, "claude-agent-sdk.query"))
    }
}
