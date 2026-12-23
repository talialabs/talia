//! SECURITY: the Node.js that runs a model. It is found as `talia-workflows`
//! finds its own (the program `TALIA_NODE` names, or `node` on `PATH`), asked
//! what it is in the environment the engine gets, and the program it says it is
//! is the one that runs.

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use talia_prims::{Clock, clock};

use super::child;
use crate::platform;

/// The oldest Node.js the packages run on.
const NEEDED: u32 = 22;
/// How long a program that did not do is not asked again.
const ASK_AGAIN_MILLIS: i64 = 60_000;
/// How long a program has to say what it is.
const ANSWER_WAIT: Duration = Duration::from_secs(10);
/// The glibc version is read as upstream's `HostProcess.GlibcVersion` reads
/// it, without the report's look at the network.
const QUESTION: &str = "process.report.excludeNetwork=true,JSON.stringify([process.versions.node,\
                        process.arch,process.execPath,\
                        process.report.getReport().header.glibcVersionRuntime??null])";

/// A Node.js that did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Found {
    /// The program to run.
    pub program: OsString,
    /// The glibc it runs on, where it runs on one.
    pub glibc: Option<String>,
}

/// The program to run, or why none does.
type Checked = Result<Found, String>;

pub(crate) struct Node {
    program: OsString,
    /// What the last check said, and until when a refusal stands.
    checked: Mutex<Option<(Checked, i64)>>,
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

    /// Whether there is a program of this name at all. It asks nothing of it.
    pub(crate) fn present(&self) -> bool {
        let program = Path::new(&self.program);
        if program.components().count() > 1 {
            return program.is_file();
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path).any(|folder| folder.join(program).is_file())
    }

    async fn ask(&self, clock: &dyn Clock, folder: &Path) -> Checked {
        let needs = format!("it needs Node.js {NEEDED} or newer");
        let asked = tokio::process::Command::new(&self.program)
            .args(["-p", QUESTION])
            .env_clear()
            .envs(child::environment())
            .current_dir(folder)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output();
        let output = clock::timeout(clock, ANSWER_WAIT, asked).await;
        let output = output.and_then(Result::ok);
        let answer = output.filter(|output| output.status.success());
        let answer = answer.and_then(|output| {
            serde_json::from_slice::<(String, String, String, Option<String>)>(&output.stdout).ok()
        });
        let Some((version, arch, program, glibc)) = answer else {
            return Err(format!(
                "{needs}: install it, or set TALIA_NODE to the program"
            ));
        };
        let major = version
            .split('.')
            .next()
            .and_then(|m| m.parse::<u32>().ok());
        if major.is_none_or(|major| major < NEEDED) {
            return Err(format!(
                "{needs} and found {version}: install a newer one, or set TALIA_NODE to it"
            ));
        }
        let wanted = platform::arch();
        if arch != wanted {
            return Err(format!(
                "{needs} built for {wanted} and found one for {arch}: install that one, or set \
                 TALIA_NODE to it"
            ));
        }
        Ok(Found {
            program: program.into(),
            glibc,
        })
    }

    /// The program that runs a model, asked in `folder`, or why none does.
    pub(crate) async fn check(&self, clock: &dyn Clock, folder: &Path) -> Checked {
        let now = clock.now_millis();
        let last = self
            .checked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match last {
            Some((Ok(found), _)) if Path::new(&found.program).is_file() => return Ok(found),
            Some((Err(reason), until)) if now < until => return Err(reason),
            _ => {}
        }
        let said = self.ask(clock, folder).await;
        let mut checked = self.checked.lock().unwrap_or_else(PoisonError::into_inner);
        *checked = Some((said.clone(), now + ASK_AGAIN_MILLIS));
        said
    }
}

#[cfg(test)]
mod tests {
    use talia_prims::clock::ManualClock;

    use super::*;

    /// A program that stands for Node.js and runs `script`. A shell writes it,
    /// so that no process of this test holds it open for writing.
    fn program(folder: &Path, name: &str, script: &str) -> anyhow::Result<OsString> {
        let path = folder.join(name);
        let written = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                r#"printf '#!/bin/sh\n%s\n' "$1" > "$0" && chmod 700 "$0""#,
            ])
            .arg(&path)
            .arg(script)
            .status()?;
        anyhow::ensure!(written.success(), "the program was not written");
        Ok(path.into())
    }

    /// Answers as a Node.js of `version` for `arch` that lives at `at`, unless
    /// it sees a variable it is not to get.
    fn says(version: &str, arch: &str, at: &str) -> String {
        format!(
            "[ -z \"$CARGO_MANIFEST_DIR\" ] && printf '%s' \
             '[\"{version}\",\"{arch}\",\"{at}\",\"2.39\"]'"
        )
    }

    async fn said(folder: &Path, name: &str, script: &str) -> anyhow::Result<Checked> {
        let node = Node::at(program(folder, name, script)?);
        Ok(node.check(&ManualClock::at(0), folder).await)
    }

    #[tokio::test]
    async fn the_program_that_was_checked_is_the_one_to_run() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let arch = platform::arch();
        let good = says("22.3.0", arch, "/opt/node/bin/node");
        let checked = said(folder.path(), "good", &good).await?;
        let found = Found {
            program: "/opt/node/bin/node".into(),
            glibc: Some("2.39".to_owned()),
        };
        assert_eq!(checked, Ok(found));

        let old = said(folder.path(), "old", &says("20.1.0", arch, "/n")).await?;
        assert!(old.is_err_and(|reason| reason.contains("found 20.1.0")));
        let other = said(folder.path(), "other", &says("22.3.0", "mips", "/n")).await?;
        assert!(other.is_err_and(|reason| reason.contains("one for mips")));
        let broken = said(folder.path(), "broken", "exit 1").await?;
        assert!(broken.is_err_and(|reason| reason.contains("set TALIA_NODE")));
        Ok(())
    }

    #[tokio::test]
    async fn a_program_that_does_not_answer_is_given_up() -> anyhow::Result<()> {
        let folder = tempfile::tempdir()?;
        let node = Node::at(program(folder.path(), "silent", "exec tail -f /dev/null")?);
        let clock = ManualClock::at(0);
        let check = node.check(&clock, folder.path());
        tokio::pin!(check);
        let checked = loop {
            tokio::select! {
                biased;
                checked = &mut check => break checked,
                () = clock.advance(Duration::from_secs(1)) => {}
            }
        };
        assert!(checked.is_err_and(|reason| reason.contains("set TALIA_NODE")));
        assert!(clock.now_millis() >= 10_000);
        Ok(())
    }
}
