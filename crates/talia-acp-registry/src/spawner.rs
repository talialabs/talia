//! Starts an added agent so that nothing it starts outlives it.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use talia_claude_cli::error::Error;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::{Connection, ExitStatus, ProcessControl};
use talia_claude_cli::{Command, ProcessSpawner, Spawner};
use talia_prims::UuidSource;

/// Names the temporary folder of one launch, which goes when the process does.
pub const RUN_TEMP: &str = "TALIA_ACP_RUN_TEMP";

/// The process, and the folder that is removed with it.
struct Swept {
    process: Arc<dyn ProcessControl>,
    folder: PathBuf,
}

#[async_trait]
impl ProcessControl for Swept {
    fn pid(&self) -> Option<u32> {
        self.process.pid()
    }

    fn terminate(&self) {
        self.process.terminate();
    }

    fn kill(&self) {
        self.process.kill();
    }

    async fn wait(&self) -> ExitStatus {
        self.process.wait().await
    }

    async fn stderr_tail(&self) -> String {
        self.process.stderr_tail().await
    }
}

impl Drop for Swept {
    fn drop(&mut self) {
        self.process.kill();
        let folder = std::mem::take(&mut self.folder);
        let remove = move || {
            if std::fs::remove_dir_all(&folder).is_err() {
                tracing::warn!("could not remove an ACP agent temp directory");
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(remove)),
            Err(_) => remove(),
        }
    }
}

/// Gives every launch a mark of its own, which the process and all that it
/// starts inherit. Ending the process group does not reach a command or an MCP
/// server in a group of its own; what carries the mark is ended with the agent.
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
        let mut command = command.clone();
        let folder = command.env.remove(OsStr::new(RUN_TEMP));
        let mut connection = spawner.spawn(&command, stderr)?;
        if let Some(folder) = folder {
            connection.control = Arc::new(Swept {
                process: connection.control,
                folder: folder.into(),
            });
        }
        Ok(connection)
    }
}

#[cfg(test)]
mod tests {
    use talia_prims::uuid::Uuids;
    use talia_prims::{ManualClock, SystemRandom};

    use super::*;

    #[tokio::test]
    async fn the_folder_of_a_launch_goes_with_its_process() {
        let root = tempfile::tempdir().expect("a folder");
        let folder = root.path().join("run-1");
        std::fs::create_dir_all(folder.join("unpacked")).expect("a folder");
        let command = Command {
            program: "/bin/sh".to_owned(),
            args: vec![
                "-c".to_owned(),
                "printf %s \"${TALIA_ACP_RUN_TEMP-unset}\"".to_owned(),
            ],
            env: [(RUN_TEMP.into(), folder.as_os_str().to_owned())]
                .into_iter()
                .collect(),
            cwd: None,
        };
        let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(ManualClock::at(0)));
        let spawner = Marked(Arc::new(uuids));
        let mut connection = spawner.spawn(&command, None).expect("started");
        let mut said = String::new();
        let read = tokio::io::AsyncReadExt::read_to_string(&mut connection.stdout, &mut said);
        read.await.expect("read");
        assert_eq!(said, "unset", "the agent is not told of the name");
        assert!(folder.exists());
        connection.control.wait().await;
        drop(connection);
        for _ in 0..1000 {
            if !folder.exists() {
                return;
            }
            tokio::task::yield_now().await;
            std::thread::yield_now();
        }
        panic!("the folder stayed");
    }
}
