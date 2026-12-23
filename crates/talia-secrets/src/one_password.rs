//! Reads secrets with the `op` command line of 1Password
//! (`secret-provider-onepassword/src/server/driver.ts`). What `op` writes holds
//! the secrets: it is never logged or put into an error, and it is not kept
//! here. Its arguments are the account and the references a person typed; a
//! secret only ever comes out.

use std::ffi::{OsStr, OsString};
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use talia_kernel::Env;
use talia_prims::Clock;
use talia_provider::Secret;
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::process::Command;

const PROGRAM: &str = "op";
/// Bounds a read long enough to reach for a fingerprint reader, short enough
/// not to wedge a rebuild.
const READ_TIMEOUT: Duration = Duration::from_secs(45);
/// How long an `op` that was given up on may take to leave.
const KILL_AFTER: Duration = Duration::from_secs(1);
/// `MAX_PROBE_OUTPUT_BYTES`, for what `op` writes to each of its streams.
const MAX_OUTPUT: usize = 8 * 1024 * 1024;

/// How `op` ended and what it wrote to stdout.
struct Ran {
    code: Option<i32>,
    stdout: String,
}

/// Why `op` could not be run. Holds nothing it wrote.
#[derive(Clone, Copy, Debug)]
enum Failure {
    NotFound,
    Spawn,
    Read,
    Output,
    Template,
}

pub(crate) struct OnePassword {
    /// What `op` is run with: the server's own environment.
    environment: Vec<(OsString, OsString)>,
    env: Env,
}

impl OnePassword {
    pub(crate) fn new(environment: Vec<(OsString, OsString)>, env: Env) -> Self {
        Self { environment, env }
    }

    /// The values of `references` under `account`, in their order; `None` for
    /// one that could not be read. One deadline covers the batch and the reads
    /// one by one; a reference not read by then is unreadable.
    pub(crate) async fn read(&self, account: &str, references: &[String]) -> Vec<Option<Secret>> {
        let mut values = vec![None; references.len()];
        let reading = async {
            if references.len() > 1 {
                match self.read_together(account, references).await {
                    Ok(Some(together)) => {
                        values = together;
                        return;
                    }
                    Ok(None) => {}
                    Err(error) => warn_unrun("inject", error),
                }
            }
            for (value, reference) in values.iter_mut().zip(references) {
                match self.read_one(account, reference).await {
                    Ok(read) => *value = read,
                    Err(error) => warn_unrun("read", error),
                }
            }
        };
        let clock: &dyn Clock = &*self.env.clock;
        if talia_prims::timeout(clock, READ_TIMEOUT, reading)
            .await
            .is_none()
        {
            tracing::warn!(
                references = references.len(),
                "1Password did not answer in time"
            );
        }
        values
    }

    async fn read_one(&self, account: &str, reference: &str) -> Result<Option<Secret>, Failure> {
        let account = format!("--account={account}");
        let args = ["read", &account, "--no-newline", reference].map(OsStr::new);
        let ran = self.run(&args).await?;
        if ran.code != Some(0) {
            tracing::warn!(
                stage = "read",
                exit_code = ran.code,
                "Could not read secret from 1Password"
            );
            return Ok(None);
        }
        Ok(non_empty(&ran.stdout))
    }

    /// One `op inject` costs one unlock for every reference in the template.
    /// The template goes through a file, and a random separator after every
    /// reference keeps one secret from shifting the others and leaves any
    /// trailing newline outside the values. `None`: read them one by one.
    async fn read_together(
        &self,
        account: &str,
        references: &[String],
    ) -> Result<Option<Vec<Option<Secret>>>, Failure> {
        let separator = format!("__talia-secret-{}__", self.env.uuids.v4());
        let template: String = references
            .iter()
            .map(|reference| format!("{{{{ {reference} }}}}{separator}"))
            .collect();
        // The file holds references, no secret, and goes when it is dropped.
        let file = tempfile::Builder::new()
            .prefix("talia-op-inject-")
            .tempfile()
            .and_then(|mut file| file.write_all(template.as_bytes()).map(|()| file))
            .map_err(|_| Failure::Template)?;
        let account = format!("--account={account}");
        let args = [
            OsStr::new("inject"),
            OsStr::new(&account),
            OsStr::new("-i"),
            file.path().as_os_str(),
        ];
        let ran = self.run(&args).await?;
        let mut parts: Vec<&str> = ran.stdout.split(&separator).collect();
        let trailing = parts.pop();
        let whole = ran.code == Some(0)
            && parts.len() == references.len()
            && trailing.is_some_and(|trailing| talia_prims::js::trim(trailing).is_empty());
        if !whole {
            tracing::warn!(
                stage = "inject",
                exit_code = ran.code,
                references = references.len(),
                "Could not batch-read secrets from 1Password"
            );
            return Ok(None);
        }
        Ok(Some(parts.into_iter().map(non_empty).collect()))
    }

    /// Where `op` is on the `PATH` it is run with. Only folders named in full
    /// count: a program in the folder the server happens to run in is not the
    /// user's `op`.
    fn program(&self) -> Option<PathBuf> {
        let mut environment = self.environment.iter().rev();
        let path = &environment.find(|(name, _)| name == "PATH")?.1;
        std::env::split_paths(path)
            .filter(|folder| folder.is_absolute())
            .map(|folder| folder.join(PROGRAM))
            .find(|file| {
                std::fs::metadata(file)
                    .is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
            })
    }

    /// `--cache=false` skips the `op daemon`, which hangs on prompts a
    /// background server cannot show.
    async fn run(&self, args: &[&OsStr]) -> Result<Ran, Failure> {
        let program = self.program().ok_or(Failure::NotFound)?;
        let mut child = Command::new(program)
            .arg("--cache=false")
            .args(args)
            .env_clear()
            .envs(self.environment.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|_| Failure::Spawn)?;
        // Ends what was started if the caller stops waiting. Not
        // `kill_on_drop`, which would kill `op` before it had a chance to leave.
        let mut group = Group {
            leader: child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .and_then(Pid::from_raw),
            clock: Arc::clone(&self.env.clock),
        };
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let (stdout, _, status) = tokio::try_join!(collect(stdout), collect(stderr), async {
            child.wait().await.map_err(|_| Failure::Read)
        })?;
        group.leader = None;
        Ok(Ran {
            code: status.code(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
        })
    }
}

async fn collect(stream: Option<impl AsyncRead + Unpin>) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    if let Some(stream) = stream {
        let mut limited = stream.take(MAX_OUTPUT as u64 + 1);
        limited
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| Failure::Read)?;
    }
    if bytes.len() > MAX_OUTPUT {
        return Err(Failure::Output);
    }
    Ok(bytes)
}

/// The process group of an `op` that still runs: asked to leave, then made to.
struct Group {
    leader: Option<Pid>,
    clock: Arc<dyn Clock>,
}

impl Drop for Group {
    fn drop(&mut self) {
        let Some(leader) = self.leader else { return };
        let _ = kill_process_group(leader, Signal::TERM);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let wait = self.clock.sleep(KILL_AFTER);
            runtime.spawn(async move {
                wait.await;
                let _ = kill_process_group(leader, Signal::KILL);
            });
        }
    }
}

/// A secret is passed on as it is: surrounding whitespace can be part of it.
fn non_empty(value: &str) -> Option<Secret> {
    (!talia_prims::js::trim(value).is_empty()).then(|| Secret::new(value))
}

fn warn_unrun(stage: &'static str, error: Failure) {
    tracing::warn!(stage, ?error, "Could not run 1Password");
}
