//! Starts an added agent so that nothing it starts outlives it.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use talia_claude_cli::error::Error;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::{Connection, ExitStatus, ProcessControl};
use talia_claude_cli::{Command, ProcessSpawner, Spawner};
use talia_prims::UuidSource;

/// Names the temporary folder of one launch, which goes when the process does.
/// Only the launch sets it: whatever else brings the name is dropped.
pub const RUN_TEMP: &str = "TALIA_ACP_RUN_TEMP";
/// How the name of such a folder starts.
pub const RUN_PREFIX: &str = "run-";

/// Whether `folder` is the temporary folder of a launch below `runs`. Nothing
/// else is ever removed.
fn is_run(folder: &Path, runs: &Path) -> bool {
    let name = folder.file_name().and_then(OsStr::to_str);
    folder.parent() == Some(runs) && name.is_some_and(|name| name.starts_with(RUN_PREFIX))
}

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

    fn gone(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        self.process.gone()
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
pub struct Marked {
    uuids: Arc<dyn UuidSource>,
    /// Where the temporary folders of launches are.
    runs: Option<PathBuf>,
}

impl Marked {
    #[must_use]
    pub fn new(uuids: Arc<dyn UuidSource>) -> Self {
        Self { uuids, runs: None }
    }

    /// Removes the temporary folder of a launch with its process, if it is one
    /// of `runs`.
    #[must_use]
    pub fn sweeping(mut self, runs: PathBuf) -> Self {
        self.runs = Some(runs);
        self
    }
}

impl Spawner for Marked {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let spawner = ProcessSpawner {
            marker: Some(self.uuids.v4()),
            ..ProcessSpawner::default()
        };
        let mut command = command.clone();
        let folder = command.env.remove(OsStr::new(RUN_TEMP)).map(PathBuf::from);
        let folder = folder.filter(|folder| {
            let runs = self.runs.as_deref();
            runs.is_some_and(|runs| is_run(folder, runs))
        });
        let mut connection = spawner.spawn(&command, stderr)?;
        if let Some(folder) = folder {
            connection.control = Arc::new(Swept {
                process: connection.control,
                folder,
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

    #[test]
    fn only_a_run_folder_of_the_run_root_is_one() {
        let runs = Path::new("/data/caches/acp-registry/run");
        assert!(is_run(&runs.join("run-Ab12"), runs));
        for other in [
            "/data/caches/acp-registry/run",
            "/data/caches/acp-registry/run/other",
            "/data/caches/acp-registry/run/run-a/deeper",
            "/data/caches/acp-registry/run/run-a/..",
            "/data/caches/acp-registry/run/../run-a",
            "/home/someone/run-a",
            "run-a",
            "",
        ] {
            assert!(!is_run(Path::new(other), runs), "{other}");
        }
    }

    /// Starts a shell that says what it was told, with `folder` named as the
    /// launch's, and waits until it is gone and dropped.
    async fn launched(spawner: &Marked, folder: &Path) -> String {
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
        let mut connection = spawner.spawn(&command, None).expect("started");
        let mut said = String::new();
        let read = tokio::io::AsyncReadExt::read_to_string(&mut connection.stdout, &mut said);
        read.await.expect("read");
        connection.control.wait().await;
        drop(connection);
        said
    }

    fn marked() -> Marked {
        let uuids = Uuids::new(Arc::new(SystemRandom), Arc::new(ManualClock::at(0)));
        Marked::new(Arc::new(uuids))
    }

    async fn gone(folder: &Path) -> bool {
        for _ in 0..1000 {
            if !folder.exists() {
                return true;
            }
            tokio::task::yield_now().await;
            std::thread::yield_now();
        }
        false
    }

    /// Whether the process is there and not yet ended.
    fn alive(pid: u32) -> bool {
        let said = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .expect("ps");
        let state = String::from_utf8_lossy(&said.stdout);
        !state.trim().is_empty() && !state.trim().starts_with('Z')
    }

    // Upstream stops at its next start what a crashed server left. Here it ends
    // when the server does: all the spawner holds is closed, as by `kill -9`.
    #[test]
    fn a_server_that_goes_away_leaves_no_agent_and_nothing_it_started() {
        let server = std::thread::spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            runtime.block_on(async {
                let command = Command {
                    program: "/bin/sh".to_owned(),
                    args: vec!["-c".to_owned(), "sleep 600 & echo $!; wait".to_owned()],
                    env: Default::default(),
                    cwd: None,
                };
                let mut connection = marked().spawn(&command, None).expect("started");
                let mut said = String::new();
                let mut lines = tokio::io::BufReader::new(&mut connection.stdout);
                tokio::io::AsyncBufReadExt::read_line(&mut lines, &mut said)
                    .await
                    .expect("read");
                let child: u32 = said.trim().parse().expect("a pid");
                assert!(alive(child));
                // Neither closed nor dropped before the runtime ends.
                std::mem::forget(connection);
                child
            })
        });
        let child = server.join().expect("the server's thread");
        let asked = std::time::Instant::now();
        while alive(child) {
            assert!(asked.elapsed().as_secs() < 10, "process {child} still runs");
            std::thread::yield_now();
        }
    }

    #[tokio::test]
    async fn the_folder_of_a_launch_goes_with_its_process() {
        let root = tempfile::tempdir().expect("a folder");
        let folder = root.path().join("run-1");
        std::fs::create_dir_all(folder.join("unpacked")).expect("a folder");
        let spawner = marked().sweeping(root.path().to_owned());
        let said = launched(&spawner, &folder).await;
        assert_eq!(said, "unset", "the agent is not told of the name");
        assert!(gone(&folder).await, "the folder stayed");
    }

    #[tokio::test]
    async fn a_folder_that_is_not_a_launchs_stays() {
        let root = tempfile::tempdir().expect("a folder");
        let runs = root.path().join("run");
        let own = root.path().join("run-of-the-user");
        std::fs::create_dir_all(&runs).expect("a folder");
        std::fs::create_dir_all(&own).expect("a folder");
        for spawner in [marked(), marked().sweeping(runs)] {
            assert_eq!(launched(&spawner, &own).await, "unset");
        }
        tokio::task::yield_now().await;
        assert!(!gone(&own).await);
    }
}
