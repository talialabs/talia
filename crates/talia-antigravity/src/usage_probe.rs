//! Asks `agy usage` what the signed-in Google account has left, and who it is
//! (`makeAntigravityUsageProbe`).
//!
//! All that opens the login is here. In the instance's own profile,
//! `antigravity-acp/`, it reads `antigravity-oauth-token`, or
//! `antigravity-oauth-token-unified` where the file
//! `antigravity-oauth-token-unified-session` selects it. `agy usage` gets a
//! copy (mode 0600) in a new folder (mode 0700) below [`HOMES`] in the
//! profile. The folder is removed once `agy` has ended, also when the reading
//! is given up, and what a killed server left is removed at the next start.
//! Nothing of it leaves the machine but what `agy` itself sends to Google.

use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest as _, Sha256};
use talia_claude_cli::transport::ProcessControl;
use talia_claude_cli::{Command, Error, Spawner};
use talia_prims::{Clock, js};
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio_util::sync::CancellationToken;

use crate::launch::{APP_DATA, Instance};
use crate::usage_limits::{self, FAILED, SIGN_IN, UPDATE};
use crate::version::{self, Version};

/// The first release with `agy usage`.
const FIRST_WITH_USAGE: Version = [1, 5, 22];
const LIMIT: Duration = Duration::from_secs(30);
/// Folder below the profile that holds the folder of each reading. Upstream has
/// them in the temporary directory.
pub(crate) const HOMES: &str = "talia-usage";
const LEGACY: &str = "antigravity-oauth-token";
const UNIFIED: &str = "antigravity-oauth-token-unified";
const UNIFIED_SELECTS: &str = "antigravity-oauth-token-unified-session";

/// The login a reading was made with, and whose it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Login {
    token: &'static str,
    fingerprint: [u8; 32],
    pub email: Option<String>,
}

/// What a reading says of the login it used.
pub(crate) enum Last {
    Keep,
    Forget,
    Read(Login),
}

pub(crate) struct Answer {
    pub limits: Value,
    /// `Read`: the windows are of this login.
    pub login: Last,
}

fn answer(limits: Value) -> Answer {
    let login = Last::Keep;
    Answer { limits, login }
}

/// What a reading needs of the machine.
pub(crate) struct Probe {
    pub instance: Arc<Instance>,
    pub spawner: Arc<dyn Spawner>,
    pub clock: Arc<dyn Clock>,
}

/// The login `agy` would use. Its 1.5.30 can keep two accounts.
fn active(folder: &Path, instance: &Instance) -> io::Result<Option<&'static str>> {
    let unified = instance.variable("AGY_UNIFIED_LOGIN").unwrap_or("");
    let unified = js::to_lower_case(js::trim(unified));
    if matches!(unified.as_str(), "" | "1" | "true" | "on")
        && folder.join(UNIFIED_SELECTS).try_exists()?
    {
        return Ok(Some(UNIFIED));
    }
    Ok(folder.join(LEGACY).try_exists()?.then_some(LEGACY))
}

/// The address in the login, if it has one, and a fingerprint of its contents.
fn identity(file: &Path) -> io::Result<(Option<String>, [u8; 32])> {
    let text = std::fs::read(file)?;
    let text = String::from_utf8_lossy(&text);
    let fingerprint = Sha256::digest(text.as_bytes()).into();
    let email = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|token| token.get("id_token_email")?.as_str().map(str::to_owned))
        .map(|email| js::trim(&email).to_owned())
        .filter(|email| !email.is_empty());
    Ok((email, fingerprint))
}

/// `accountEmail`: whose the login is, without asking `agy`. The address it
/// gave for this very login counts over the one in the file.
pub(crate) fn account_email(instance: &Instance, last: Option<&Login>) -> Option<String> {
    if !instance.uses_browser() {
        return None;
    }
    let folder = instance.profile.join(APP_DATA);
    let token = active(&folder, instance).ok()??;
    let (email, fingerprint) = identity(&folder.join(token)).ok()?;
    match last {
        Some(last) if last.token == token && last.fingerprint == fingerprint => last.email.clone(),
        _ => email,
    }
}

/// `applyAuthResult: email=…` in `agy`'s log of this run.
fn email_in_log(log: &str) -> Option<String> {
    const MARK: &str = "server_oauth.go:";
    log.match_indices(MARK).find_map(|(at, _)| {
        let rest = &log[at + MARK.len()..];
        let number = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if number == 0 {
            return None;
        }
        let rest = rest[number..].strip_prefix("] applyAuthResult: email=")?;
        let ends = |c: char| c == ',' || js::is_js_whitespace(c);
        let (email, rest) = rest.split_at(rest.find(ends)?);
        let (name, host) = email.split_once('@')?;
        let is_address = !name.is_empty() && !host.is_empty() && !host.contains('@');
        (is_address && rest.starts_with(", authMethod=")).then(|| email.to_owned())
    })
}

/// `removeOldCopy`: older builds of upstream left a copy of the login in a
/// folder of the profile.
pub(crate) fn remove_old_copy(instance: &Instance) {
    let old = instance.profile.join("usage-home/.gemini/antigravity-cli");
    match std::fs::remove_file(old.join(LEGACY)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            tracing::warn!(%error, "could not remove an old copy of the Antigravity login");
        }
        _ => {}
    }
}

struct EndOfRun(Arc<dyn ProcessControl>);

impl Drop for EndOfRun {
    /// Also what `agy` started, and `agy` itself when the reading is given up.
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// The first `limit` bytes of all there is.
async fn head_of(mut from: impl AsyncRead + Unpin, limit: usize) -> io::Result<String> {
    let mut kept = Vec::new();
    let mut chunk = vec![0; 16 * 1024];
    loop {
        let read = from.read(&mut chunk).await?;
        if read == 0 {
            return Ok(String::from_utf8_lossy(&kept).into_owned());
        }
        let room = limit.saturating_sub(kept.len()).min(read);
        kept.extend_from_slice(&chunk[..room]);
    }
}

fn write_private(file: &Path, contents: &[u8]) -> io::Result<()> {
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)?;
    to.write_all(contents)
}

/// The login changed while `agy` used its copy.
struct Changed;

fn given_up() -> io::Error {
    io::Error::other("the reading was given up")
}

impl Probe {
    /// One reading, at most 30 seconds. `program`: the `agy` that sessions run
    /// and its version, if there is one. `stop` gives it up: the future is then
    /// still to be awaited, so that `agy` has ended and its folder is gone.
    pub async fn read(
        &self,
        program: Option<&(PathBuf, Option<String>)>,
        now: &str,
        stop: &CancellationToken,
    ) -> Answer {
        let failed = || usage_limits::unavailable(now, "probeFailed", Some(FAILED));
        let stop = stop.child_token();
        let twice = async {
            let mut forgot = false;
            for _ in 0..2 {
                match self.once(program, now, &stop).await {
                    Ok(Ok(read)) => return read,
                    Ok(Err(Changed)) => forgot = true,
                    Err(error) => {
                        if !stop.is_cancelled() {
                            tracing::warn!(%error, "Antigravity usage read failed");
                        }
                        break;
                    }
                }
            }
            let mut answer = answer(failed());
            if forgot {
                answer.login = Last::Forget;
            }
            answer
        };
        tokio::pin!(twice);
        tokio::select! {
            read = &mut twice => read,
            () = self.clock.sleep(LIMIT) => {
                tracing::warn!("Antigravity usage read took too long");
                stop.cancel();
                twice.await;
                answer(failed())
            }
        }
    }

    async fn once(
        &self,
        program: Option<&(PathBuf, Option<String>)>,
        now: &str,
        stop: &CancellationToken,
    ) -> io::Result<Result<Answer, Changed>> {
        let unsupported = |message| answer(usage_limits::unavailable(now, "unsupported", message));
        let failed = || answer(usage_limits::unavailable(now, "probeFailed", Some(FAILED)));
        // Sign-ins with a key or an Agent Platform have no account quota.
        if !self.instance.uses_browser() {
            return Ok(Ok(unsupported(None)));
        }
        remove_old_copy(&self.instance);
        let folder = self.instance.profile.join(APP_DATA);
        let token = active(&folder, &self.instance)?;
        // Sessions keep the login in a file of the profile, so without one
        // nothing else (a keyring, a terminal's login) is asked.
        let token = match token {
            Some(token) if folder.join(token).try_exists()? => token,
            _ => {
                let mut answer = unsupported(Some(SIGN_IN));
                answer.login = Last::Forget;
                return Ok(Ok(answer));
            }
        };
        let Some((program, installed)) = program else {
            return Ok(Ok(failed()));
        };
        let old = installed.as_deref().and_then(version::parse);
        if old.is_some_and(|version| version < FIRST_WITH_USAGE) {
            return Ok(Ok(unsupported(Some(UPDATE))));
        }

        if stop.is_cancelled() {
            return Err(given_up());
        }
        let homes = self.instance.profile.join(HOMES);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&homes)?;
        let home = tempfile::Builder::new()
            .prefix("talia-agy-usage-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(homes)?;
        let read = self.run(program, token, home.path(), now, stop).await;
        if let Err(error) = home.close() {
            tracing::warn!(%error, "could not remove a copy of the Antigravity login");
        }
        read
    }

    /// Runs `agy` on a copy of the login `token` in `home`. It has ended when
    /// this returns.
    async fn run(
        &self,
        program: &Path,
        token: &'static str,
        home: &Path,
        now: &str,
        stop: &CancellationToken,
    ) -> io::Result<Result<Answer, Changed>> {
        let unsupported = |message| answer(usage_limits::unavailable(now, "unsupported", message));
        let failed = || answer(usage_limits::unavailable(now, "probeFailed", Some(FAILED)));
        let folder = self.instance.profile.join(APP_DATA);
        let log = home.join("usage.log");
        let copies = home.join(".gemini/antigravity-cli");
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&copies)?;
        let copy = copies.join(token);
        write_private(&copy, &std::fs::read(folder.join(token))?)?;
        if token == UNIFIED {
            write_private(&copies.join(UNIFIED_SELECTS), b"")?;
        }
        let (stored_email, fingerprint) = identity(&copy)?;

        let command = Command {
            program: program.display().to_string(),
            args: vec![
                "--log-file".to_owned(),
                log.display().to_string(),
                "usage".to_owned(),
                "--json".to_owned(),
            ],
            env: self.instance.usage_environment(home),
            cwd: Some(home.to_owned()),
        };
        let errors = Arc::new(Mutex::new(String::new()));
        let heard = Arc::clone(&errors);
        let hear = move |chunk: &str| {
            let mut errors = heard.lock().unwrap_or_else(PoisonError::into_inner);
            if errors.len() < 16 * 1024 {
                errors.push_str(chunk);
            }
        };
        let agy =
            self.spawner
                .spawn(&command, Some(Arc::new(hear)))
                .map_err(|error| match error {
                    Error::Spawn(cause) => {
                        io::Error::new(cause.kind(), format!("agy could not be started: {cause}"))
                    }
                    other => io::Error::other(other),
                })?;
        let _end = EndOfRun(Arc::clone(&agy.control));
        drop(agy.stdin);
        let ran = async {
            let stdout = head_of(agy.stdout, 256 * 1024).await?;
            let status = agy.control.wait().await;
            // Waits for the last of its errors.
            agy.control.stderr_tail().await;
            io::Result::Ok((stdout, status))
        };
        let ran = tokio::select! {
            ran = ran => Some(ran),
            () = stop.cancelled() => None,
        };
        let Some(ran) = ran else {
            agy.control.kill();
            agy.control.wait().await;
            return Err(given_up());
        };
        let (stdout, status) = ran?;
        let stderr = errors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();

        // A session may have replaced the login meanwhile.
        if active(&folder, &self.instance)? != Some(token)
            || identity(&folder.join(token))?.1 != fingerprint
        {
            return Ok(Err(Changed));
        }
        if status.success() {
            let (limits, has_windows) = usage_limits::of_output(&stdout, now);
            if !has_windows {
                return Ok(Ok(answer(limits)));
            }
            // The answer names nobody: the log of this run does, or the login.
            let said = match tokio::fs::File::open(&log).await {
                Ok(log) => head_of(log.take(256 * 1024), 256 * 1024).await.ok(),
                Err(_) => None,
            };
            let email = said.as_deref().and_then(email_in_log).or(stored_email);
            let login = Last::Read(Login {
                token,
                fingerprint,
                email,
            });
            return Ok(Ok(Answer { limits, login }));
        }
        let errors = stderr.to_ascii_lowercase();
        if errors.contains("please sign in") {
            let mut answer = unsupported(Some(SIGN_IN));
            answer.login = Last::Forget;
            return Ok(Ok(answer));
        }
        // A release of unknown version says what it is by refusing the word.
        if stderr.contains("unexpected argument \"usage\"") {
            return Ok(Ok(unsupported(Some(UPDATE))));
        }
        tracing::warn!(code = ?status.code, "Antigravity usage read failed");
        Ok(Ok(failed()))
    }
}
