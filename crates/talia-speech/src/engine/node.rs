//! The Node.js that runs a model, found as `talia-workflows` finds its own:
//! the program `TALIA_NODE` names, or `node` on `PATH`.

use std::ffi::{OsStr, OsString};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};

use talia_prims::Clock;

/// The oldest Node.js the packages run on.
const NEEDED: u32 = 22;
/// How long a program that did not do is not asked again.
const ASK_AGAIN_MILLIS: i64 = 60_000;

pub(crate) struct Node {
    program: OsString,
    /// What the last check said, and until when a refusal stands.
    checked: Mutex<Option<(Result<(), String>, i64)>>,
}

impl Node {
    /// `TALIA_NODE`, or `node`.
    pub(crate) fn from_environment() -> Self {
        let program = std::env::var_os("TALIA_NODE").filter(|value| !value.is_empty());
        Self::at(program.unwrap_or_else(|| "node".into()))
    }

    pub(crate) fn at(program: OsString) -> Self {
        Self {
            program,
            checked: Mutex::new(None),
        }
    }

    pub(crate) fn program(&self) -> &OsStr {
        &self.program
    }

    /// Whether there is a program of this name at all. It asks nothing of it.
    pub(crate) fn present(&self) -> bool {
        let program = std::path::Path::new(&self.program);
        if program.components().count() > 1 {
            return program.is_file();
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path).any(|folder| folder.join(program).is_file())
    }

    async fn ask(&self) -> Result<(), String> {
        let asked = tokio::process::Command::new(&self.program)
            .args(["-p", "process.versions.node"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = asked.await.ok().filter(|output| output.status.success());
        let Some(output) = output else {
            return Err(format!(
                "it needs Node.js {NEEDED} or newer: install it, or set TALIA_NODE to the program"
            ));
        };
        let version = String::from_utf8_lossy(&output.stdout);
        let version = version.trim();
        let major = version
            .split('.')
            .next()
            .and_then(|m| m.parse::<u32>().ok());
        if major.is_some_and(|major| major >= NEEDED) {
            return Ok(());
        }
        Err(format!(
            "it needs Node.js {NEEDED} or newer and found {version}: install a newer one, or \
             set TALIA_NODE to it"
        ))
    }

    /// Why this program cannot run a model, if it cannot.
    pub(crate) async fn unfit(&self, clock: &dyn Clock) -> Option<String> {
        let now = clock.now_millis();
        let last = self
            .checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match last {
            Some((Ok(()), _)) => return None,
            Some((Err(reason), until)) if now < until => return Some(reason),
            _ => {}
        }
        let said = self.ask().await;
        let mut checked = self.checked.lock().unwrap_or_else(PoisonError::into_inner);
        *checked = Some((said.clone(), now + ASK_AGAIN_MILLIS));
        said.err()
    }
}
