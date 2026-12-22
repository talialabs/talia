//! One run of `codex` that is not an app-server, from its start to its end.

use std::sync::Arc;

use talia_codex_client::{Command, Control, Error};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::host::Host;

pub(crate) struct Ran {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

/// Ends the run and what it started when nobody waits for it any more.
struct Kill(Arc<dyn Control>);

impl Drop for Kill {
    fn drop(&mut self) {
        self.0.kill();
    }
}

pub(crate) async fn run(host: &Host, command: &Command, input: &str) -> Result<Ran, Error> {
    let connection = (host.spawn)(command)?;
    let kill = Kill(Arc::clone(&connection.control));
    let (mut stdin, mut stdout) = (connection.stdin, connection.stdout);
    let write = async move {
        // One that ends without reading says why on its way out.
        let _ = stdin.write_all(input.as_bytes()).await;
        let _ = stdin.shutdown().await;
    };
    let mut bytes = Vec::new();
    let ((), _, status) = tokio::join!(write, stdout.read_to_end(&mut bytes), kill.0.wait());
    Ok(Ran {
        stdout: String::from_utf8_lossy(&bytes).into_owned(),
        stderr: kill.0.stderr_tail().await,
        code: status.code,
    })
}
