//! M4A (`m4a.ts`): the `ffmpeg` on this machine turns it into PCM for a model
//! here, as upstream does. Without one M4A only goes on to providers.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use talia_prims::{Clock, clock};
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::engine::child;
use crate::upload::has_m4a_header;

/// The most a recording may decode to: the duration of a 1 GiB upload of
/// floats.
const LIMIT: u64 = 512 << 20;
const WAIT: Duration = Duration::from_secs(30);
/// How many recordings are decoded at once.
const AT_ONCE: usize = 2;

/// What `ffmpeg` is asked, before and after the file: MPEG-4 and AAC only,
/// with nothing outside the file read, to 16 kHz mono signed 16-bit.
const BEFORE: [&str; 16] = [
    "-nostdin",
    "-v",
    "error",
    "-xerror",
    "-protocol_whitelist",
    "file",
    "-f",
    "mov",
    "-enable_drefs",
    "0",
    "-codec_whitelist",
    "aac",
    "-threads",
    "1",
    "-i",
    "",
];
const AFTER: [&str; 9] = [
    "-map", "0:a:0", "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1",
];

/// The first `ffmpeg` on `PATH`.
pub(crate) fn find() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("ffmpeg"))
        .find(|program| {
            program
                .metadata()
                .is_ok_and(|held| held.is_file() && held.permissions().mode() & 0o111 != 0)
        })
}

pub(crate) struct Decoder {
    program: Option<PathBuf>,
    turns: Semaphore,
}

impl Decoder {
    pub(crate) fn new(program: Option<PathBuf>) -> Self {
        Self {
            program,
            turns: Semaphore::new(AT_ONCE),
        }
    }

    /// Whether M4A is decoded here.
    pub(crate) fn present(&self) -> bool {
        self.program.is_some()
    }

    /// The samples of `audio`, or nothing when it is no M4A file that can be
    /// decoded here.
    pub(crate) async fn decode(&self, audio: &[u8], clock: &dyn Clock) -> Option<Vec<u8>> {
        if !has_m4a_header(audio) {
            return None;
        }
        let program = self.program.as_deref()?;
        let _turn = self.turns.acquire().await.ok()?;
        clock::timeout(clock, WAIT, run(program, audio.to_vec())).await?
    }
}

/// The program and what it started: `ffmpeg` may be a script that runs the
/// real one. Dropped, all of it is ended.
struct Group(Option<Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0
            && let Err(error) = kill_process_group(group, Signal::KILL)
        {
            tracing::debug!(%error, "the decoder was gone already");
        }
    }
}

async fn run(program: &Path, audio: Vec<u8>) -> Option<Vec<u8>> {
    // A recorder may write the index after the samples, so it is read from a
    // file, where it can be sought.
    let written = tokio::task::spawn_blocking(move || {
        let file = tempfile::Builder::new().suffix(".m4a").tempfile()?;
        std::fs::write(file.path(), audio)?;
        Ok::<_, std::io::Error>(file)
    });
    let file = match written.await {
        Ok(Ok(file)) => file,
        failed => {
            tracing::warn!(?failed, "a recording could not be written to be decoded");
            return None;
        }
    };
    let mut command = Command::new(program);
    command
        .args(&BEFORE[..BEFORE.len() - 1])
        .arg(file.path())
        .args(AFTER)
        .env_clear()
        .envs(child::environment())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    let mut process = command.spawn().ok()?;
    let id = process.id().and_then(|id| i32::try_from(id).ok());
    let mut group = Group(id.and_then(Pid::from_raw));
    let mut samples = Vec::new();
    let mut out = process.stdout.take()?.take(LIMIT + 1);
    out.read_to_end(&mut samples).await.ok()?;
    let length = u64::try_from(samples.len()).unwrap_or(u64::MAX);
    if length > LIMIT {
        return None;
    }
    let done = process.wait().await.ok()?;
    // Its number may be another's from here on.
    group.0 = None;
    let whole = !samples.is_empty() && samples.len().is_multiple_of(2);
    (done.success() && whole).then_some(samples)
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use serde_json::Value;
    use talia_prims::clock::ManualClock;

    use super::*;

    /// What upstream's decoder asked the made-up `ffmpeg`, and made of what it
    /// answered (`tests/upstream/record-m4a.mjs`).
    #[tokio::test]
    async fn decodes_as_upstream_does() -> anyhow::Result<()> {
        let recorded: Value = serde_json::from_str(include_str!("../tests/upstream/m4a.json"))?;
        let folder = tempfile::tempdir()?;
        let program = folder.path().join("ffmpeg");
        // A process of its own writes it, so that none of this test holds it
        // open for writing when it is run.
        let copied = std::process::Command::new("/bin/sh")
            .args(["-c", r#"cp "$1" "$0" && chmod 700 "$0""#])
            .arg(&program)
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/it/ffmpeg.sh"))
            .status()?;
        anyhow::ensure!(copied.success(), "not copied");
        let decoder = Decoder::new(Some(program.clone()));
        let clock = ManualClock::at(0);
        let cases = recorded["cases"].as_array().into_iter().flatten();
        for case in cases {
            let audio = case["audio"].as_str().unwrap_or_default();
            let audio = base64::engine::general_purpose::STANDARD.decode(audio)?;
            let samples = decoder.decode(&audio, &clock).await;
            let samples = samples.map(|s| base64::engine::general_purpose::STANDARD.encode(s));
            assert_eq!(samples.as_deref(), case["samples"].as_str(), "{case}");
        }
        let asked = std::fs::read_to_string(folder.path().join("ffmpeg.args"))?;
        let asked = asked
            .lines()
            .map(|line| {
                if line.ends_with(".m4a") {
                    "<input>"
                } else {
                    line
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(serde_json::to_value(asked)?, recorded["arguments"]);
        let none = Decoder::new(None);
        assert_eq!(none.decode(b"\0\0\0\x18ftypM4A ", &clock).await, None);
        Ok(())
    }
}
