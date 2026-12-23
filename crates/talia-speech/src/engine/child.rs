//! SECURITY: how the engine's process is started and ended, and what it is
//! told.
//!
//! The process is Node.js running `host/host.mjs`, which this server writes
//! into its state folder. It gets a few variables of the server's environment
//! and no others, so no key or token is among them. It and whatever it starts
//! are one process group, which is killed when the [`Child`] is dropped; a
//! process whose server died ends when its input closes.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};

use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Map, Value};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;

/// The host's files, built into the server.
const HOST: [(&str, &str); 6] = [
    ("host.mjs", include_str!("../../host/host.mjs")),
    (
        "upstream-cleanup.mjs",
        include_str!("../../host/upstream-cleanup.mjs"),
    ),
    (
        "upstream-math.mjs",
        include_str!("../../host/upstream-math.mjs"),
    ),
    (
        "upstream-dictation.mjs",
        include_str!("../../host/upstream-dictation.mjs"),
    ),
    (
        "upstream-synthesis.mjs",
        include_str!("../../host/upstream-synthesis.mjs"),
    ),
    (
        "upstream-words.mjs",
        include_str!("../../host/upstream-words.mjs"),
    ),
];

/// What of this server's environment the engine sees: where programs and
/// caches are, how text is written, and how graphics drivers are found.
const PASSED: [&str; 12] = [
    "PATH",
    "HOME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "LD_LIBRARY_PATH",
    "CUDA_VISIBLE_DEVICES",
    "HIP_VISIBLE_DEVICES",
    "ROCR_VISIBLE_DEVICES",
];
const PASSED_FAMILIES: [&str; 3] = ["GGML_", "MESA_", "VK_"];

/// How much of what a native library printed is kept for the log.
const TAIL: usize = 2000;
/// The longest message and the longest run of bytes the engine may send.
const MAX_MESSAGE: u32 = 16 * 1024 * 1024;
const MAX_BYTES: u32 = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub(crate) enum ChildError {
    /// The process ended, or an exchange with it was left half done.
    #[error("the speech process stopped: {0}")]
    Stopped(String),
    /// It answered that it could not.
    #[error("{0}")]
    Said(String),
}

/// Samples that go with a message, as the array the script expects.
pub(crate) struct Samples<'a> {
    /// The message's property that holds them.
    pub name: &'static str,
    /// `f32` or `s16`.
    pub kind: &'static str,
    pub bytes: &'a [u8],
}

/// Writes the host's files into `folder`.
pub(crate) fn put_host(folder: &Path) -> io::Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    for (name, text) in HOST {
        let path = folder.join(name);
        if std::fs::read_to_string(&path).is_ok_and(|held| held == text) {
            continue;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        io::Write::write_all(&mut file, text.as_bytes())?;
    }
    Ok(())
}

/// The server's environment as the engine gets it.
pub(crate) fn environment() -> Vec<(OsString, OsString)> {
    std::env::vars_os()
        .filter(|(name, _)| passed(name))
        .collect()
}

fn passed(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        PASSED.contains(&name) || PASSED_FAMILIES.iter().any(|f| name.starts_with(f))
    })
}

pub(crate) struct Child {
    process: tokio::process::Child,
    group: Option<Pid>,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    tail: Arc<Mutex<Vec<u8>>>,
    /// An exchange began and did not end, so what comes next is not its answer.
    broken: bool,
}

impl Drop for Child {
    fn drop(&mut self) {
        // Never ask a library to let go while it works: the process goes, and
        // the system takes back what it held.
        self.kill();
    }
}

impl Child {
    /// Starts `script` of the host in `folder`, with `variables` besides.
    pub(crate) fn start(
        node: &OsStr,
        folder: &Path,
        script: &str,
        variables: &[(&str, &OsStr)],
    ) -> io::Result<Self> {
        // The answers go out on descriptor 3, which a shell makes of the pipe
        // that was stdout; whatever a library prints goes to stderr.
        let mut process = Command::new("/bin/sh")
            .args(["-c", r#"exec "$0" "$1" "$2" 3>&1 1>&2"#])
            .arg(node)
            .arg(folder.join("host.mjs"))
            .arg(script)
            .env_clear()
            .envs(environment())
            .envs(variables.iter().copied())
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        let group = process
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw);
        let pipes = (
            process.stdin.take(),
            process.stdout.take(),
            process.stderr.take(),
        );
        let (Some(input), Some(output), Some(errors)) = pipes else {
            return Err(io::Error::other("the process has no pipes"));
        };
        let tail = Arc::default();
        tokio::spawn(keep_tail(errors, Arc::clone(&tail)));
        Ok(Self {
            process,
            group,
            input,
            output: BufReader::new(output),
            tail,
            broken: false,
        })
    }

    /// Ends the process and all it started.
    fn kill(&mut self) {
        if let Some(group) = self.group
            && let Err(error) = kill_process_group(group, Signal::KILL)
        {
            tracing::debug!(%error, "the speech process was gone already");
        }
        let _ = self.process.start_kill();
    }

    /// Whether it can no longer be asked anything.
    pub(crate) fn broken(&self) -> bool {
        self.broken
    }

    /// Whether it can still be asked: it has not ended by itself either.
    pub(crate) fn alive(&mut self) -> bool {
        !self.broken && matches!(self.process.try_wait(), Ok(None))
    }

    fn stopped(&self) -> ChildError {
        let tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        ChildError::Stopped(String::from_utf8_lossy(&tail).trim().to_owned())
    }

    /// Sends one message and waits for its answer. A caller that stops
    /// waiting leaves the process unusable.
    pub(crate) async fn request(
        &mut self,
        message: Value,
        samples: Option<Samples<'_>>,
    ) -> Result<Value, ChildError> {
        if std::mem::replace(&mut self.broken, true) {
            return Err(self.stopped());
        }
        let reply = self.exchange(message, samples).await;
        self.answered(reply).await
    }

    /// Sends one message whose answer comes after others, each of which goes
    /// to `heard` with its bytes. Once `given_up` ends, the worker is told to
    /// stop, and its answer still comes. A caller that stops waiting leaves
    /// the process unusable.
    pub(crate) async fn converse(
        &mut self,
        message: Value,
        given_up: impl Future<Output = ()>,
        heard: mpsc::Sender<(Value, Vec<u8>)>,
    ) -> Result<(), ChildError> {
        if std::mem::replace(&mut self.broken, true) {
            return Err(self.stopped());
        }
        let reply = async {
            send(&mut self.input, &message, &[]).await?;
            let (input, output) = (&mut self.input, &mut self.output);
            let answer = async {
                loop {
                    let (message, bytes) = receive(output).await?;
                    if message["type"] == "t3-synthesis-reply" {
                        return io::Result::Ok(message);
                    }
                    // Nobody listening any more: it is read all the same.
                    let _ = heard.send((message, bytes)).await;
                }
            };
            let stop = async {
                given_up.await;
                let cancel = serde_json::json!({ "kind": "cancel" });
                if let Err(error) = send(input, &cancel, &[]).await {
                    tracing::debug!(%error, "the speech process could not be told to stop");
                }
                std::future::pending::<()>().await;
            };
            tokio::pin!(answer, stop);
            tokio::select! {
                answer = &mut answer => answer,
                () = &mut stop => answer.await,
            }
        };
        let reply = reply.await;
        self.answered(reply).await.map(|_| ())
    }

    /// What the answer to a message comes to.
    async fn answered(&mut self, reply: io::Result<Value>) -> Result<Value, ChildError> {
        let Ok(mut reply) = reply else {
            // It is of no more use. The last of what it printed may still be on
            // its way.
            self.kill();
            let _ = self.process.wait().await;
            self.group = None;
            tokio::task::yield_now().await;
            return Err(self.stopped());
        };
        self.broken = false;
        if reply.get("ok").and_then(Value::as_bool) == Some(true) {
            return Ok(reply);
        }
        let said = reply.get_mut("error").map(Value::take);
        let said = said.as_ref().and_then(Value::as_str);
        Err(ChildError::Said(
            said.unwrap_or("Native speech failed.").to_owned(),
        ))
    }

    async fn exchange(
        &mut self,
        mut message: Value,
        samples: Option<Samples<'_>>,
    ) -> io::Result<Value> {
        let bytes = samples.map_or(&[][..], |samples| {
            if let Some(message) = message.as_object_mut() {
                named(message, samples.name, samples.kind);
            }
            samples.bytes
        });
        send(&mut self.input, &message, bytes).await?;
        // No answer to these carries bytes worth keeping.
        Ok(receive(&mut self.output).await?.0)
    }
}

/// Writes one message and its bytes.
async fn send(input: &mut ChildStdin, message: &Value, bytes: &[u8]) -> io::Result<()> {
    let text = serde_json::to_vec(message)?;
    let length = |bytes: &[u8]| {
        u32::try_from(bytes.len()).map_err(|_| io::Error::other("the message is too long"))
    };
    let mut head = [0; 8];
    head[..4].copy_from_slice(&length(&text)?.to_le_bytes());
    head[4..].copy_from_slice(&length(bytes)?.to_le_bytes());
    input.write_all(&head).await?;
    input.write_all(&text).await?;
    input.write_all(bytes).await?;
    input.flush().await
}

/// Reads one message and its bytes.
async fn receive(output: &mut BufReader<ChildStdout>) -> io::Result<(Value, Vec<u8>)> {
    let text = output.read_u32_le().await?;
    let length = output.read_u32_le().await?;
    if text > MAX_MESSAGE || length > MAX_BYTES {
        return Err(io::Error::other("the answer is too long"));
    }
    let mut message = vec![0; text as usize];
    output.read_exact(&mut message).await?;
    let mut bytes = Vec::new();
    let taken = output
        .take(u64::from(length))
        .read_to_end(&mut bytes)
        .await?;
    if taken != length as usize {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
    }
    Ok((serde_json::from_slice(&message)?, bytes))
}

/// Says in the message where its samples go.
fn named(message: &mut Map<String, Value>, name: &str, kind: &str) {
    message.insert("$bytes".to_owned(), name.into());
    message.insert("$type".to_owned(), kind.into());
}

async fn keep_tail(mut errors: ChildStderr, tail: Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0; 1024];
    while let Ok(read @ 1..) = errors.read(&mut chunk).await {
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        tail.extend_from_slice(&chunk[..read]);
        let over = tail.len().saturating_sub(TAIL);
        tail.drain(..over);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt as _;

    use serde_json::json;

    use super::*;

    /// `node` on `PATH`, or else the one the upstream checkout runs on, which
    /// a build machine may have alone.
    fn node() -> OsString {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if std::env::split_paths(&path).any(|folder| folder.join("node").is_file()) {
            return "node".into();
        }
        let kept = std::env::home_dir().map(|home| home.join(".local/share/talia"));
        let kept = kept.and_then(|kept| std::fs::read_dir(kept).ok());
        let mut found = kept
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("bin/node"))
            .filter(|program| program.is_file());
        found.next().map_or_else(|| "node".into(), Into::into)
    }

    #[test]
    fn the_engine_gets_no_secrets() {
        for name in [
            "PATH",
            "HOME",
            "GGML_VK_VISIBLE_DEVICES",
            "VK_ICD_FILENAMES",
        ] {
            assert!(passed(name.as_ref()), "{name}");
        }
        let kept = [
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "GH_TOKEN",
            "SSH_AUTH_SOCK",
            "NODE_OPTIONS",
            "LD_PRELOAD",
            "TALIA_NODE",
            "TRANSCRIBE_LIBRARY",
        ];
        for name in kept {
            assert!(!passed(name.as_ref()), "{name}");
        }
    }

    /// A server that is killed closes the pipe to the engine, and no more.
    #[tokio::test]
    async fn the_engine_ends_when_the_pipe_to_the_server_closes() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        put_host(folder.path())?;
        let mut child = Child::start(&node(), folder.path(), "upstream-dictation.mjs", &[])?;
        // It is up, and waits for the next message.
        let message = json!({ "kind": "words", "text": "", "dictionary": [] });
        child.request(message, None).await?;
        let other = Command::new("/bin/true").stdin(Stdio::piped()).spawn()?;
        let other = other.stdin.ok_or_else(|| anyhow::anyhow!("no pipe"))?;
        drop(std::mem::replace(&mut child.input, other));
        let status = child.process.wait().await?;
        assert_eq!(status.signal(), Some(Signal::KILL.as_raw()), "{status}");
        Ok(())
    }
}
