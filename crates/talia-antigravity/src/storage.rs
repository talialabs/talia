//! A full disk (`AntigravityPromptFailure.ts`). `agy` writes what went wrong
//! only to its log and leaves with status 2, so the log is read when it does.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use talia_acp::error::AcpError;
use talia_acp::regex;
use talia_claude_cli::error::Error;
use talia_claude_cli::handlers::StderrHandler;
use talia_claude_cli::transport::{Connection, ExitStatus, ProcessControl};
use talia_claude_cli::{Command, Spawner};

pub const CODE: &str = "provider_storage_full";
pub const MESSAGE: &str = "Antigravity could not save the turn because its disk or database was full. Check free space on the machine running T3 Code before retrying.";

/// Ends the last of what was heard of a process that left for a full disk.
const MARK: &str = "talia: the disk of the agent is full";
/// How much of the end of a log is read.
const TAIL: u64 = 256 * 1024;
/// How far before the abort, in UTF-16 units, the reason stands.
const BEFORE: usize = 8192;

regex!(
    FULL,
    r"(?m)^[EW][0-9]{4} [^\n\r\x{2028}\x{2029}]*\.go:[0-9]+\] [^\n\r\x{2028}\x{2029}]*: (?:no space left on device|database or disk is full)(?:$|[\r\x{2028}\x{2029}])"
);

/// Whether the log says, just before the process gave up, that the disk or
/// the database is full.
#[must_use]
pub fn disk_full(log: &Path) -> bool {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = File::open(log)?;
        let size = file.metadata()?.len();
        file.seek(SeekFrom::Start(size.saturating_sub(TAIL)))?;
        let mut bytes = Vec::new();
        file.take(TAIL).read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    let Ok(bytes) = read() else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    // A stack dump can follow the abort.
    let end = text.rfind("\nSIGABRT: abort").unwrap_or(text.len());
    let head = &text[..end];
    let mut units = 0;
    let far = head.char_indices().rev().find(|(_, character)| {
        units += character.len_utf16();
        units > BEFORE
    });
    let start = far.map_or(0, |(at, character)| at + character.len_utf8());
    FULL.is_match(&head[start..])
}

/// Whether this is the end of a process that [`Diagnosed`] found out about.
#[must_use]
pub fn storage_full(error: &AcpError) -> bool {
    matches!(error, AcpError::Exited { stderr, .. } if stderr.ends_with(MARK))
}

/// Looks into the log of an `agy` that left with status 2.
pub struct Diagnosed(pub Arc<dyn Spawner>);

struct Watched {
    control: Arc<dyn ProcessControl>,
    log: PathBuf,
}

#[async_trait]
impl ProcessControl for Watched {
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
        self.control.wait().await
    }

    fn gone(&self) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        self.control.gone()
    }

    async fn stderr_tail(&self) -> String {
        let said = self.control.stderr_tail().await;
        if self.control.wait().await.code != Some(2) {
            return said;
        }
        let log = self.log.clone();
        let full = tokio::task::spawn_blocking(move || disk_full(&log)).await;
        if full.unwrap_or(false) {
            format!("{said}\n{MARK}")
        } else {
            said
        }
    }
}

impl Spawner for Diagnosed {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        let connection = self.0.spawn(command, stderr)?;
        let mut args = command.args.iter();
        let log = args.find(|arg| *arg == "--log-file").and(args.next());
        Ok(match log {
            Some(log) => Connection {
                control: Arc::new(Watched {
                    control: connection.control,
                    log: PathBuf::from(log),
                }),
                ..connection
            },
            None => connection,
        })
    }
}
