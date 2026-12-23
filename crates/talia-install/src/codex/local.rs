//! A Codex that the user installed (`resolveLocal` of `CodexInstallation.ts`,
//! `localBinaryProbe.ts`). Where one serves, upstream uses it and downloads
//! nothing.

use std::collections::HashMap;
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use talia_claude_cli::executable::find_on_path;
use talia_claude_cli::{Command, Env};
use talia_prims::{Clock, UuidSource, clock, js};

use crate::codex::release::is_version;
use crate::run;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// A check that failed can be a passing thing.
const RETRY_AFTER: Duration = Duration::from_secs(60);
/// A launcher's own file does not show that it now starts another Codex.
const LAUNCHER_AGE: Duration = Duration::from_secs(5 * 60);
const SAID_BYTES: u64 = 64 * 1024;
const PACKAGE_BYTES: u64 = 1024 * 1024;

/// A `codex` of the user's that serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    /// As it was found: a version manager's link dispatches by its own name.
    pub program: PathBuf,
    pub version: String,
}

/// What a probe of one file told.
struct Probed {
    fingerprint: String,
    version: Option<String>,
    until: Option<Duration>,
}

/// What a file shows without being run.
struct Seen {
    program: PathBuf,
    fingerprint: String,
    /// Whether the fingerprint shows every change to another Codex.
    lasting: bool,
}

pub struct Finder {
    env: Env,
    managed: PathBuf,
    clock: Arc<dyn Clock>,
    uuids: Arc<dyn UuidSource>,
    probed: Mutex<HashMap<PathBuf, Probed>>,
}

fn is_launcher(real: &Path) -> bool {
    let name = real.file_name().and_then(|it| it.to_str()).unwrap_or("");
    let name = name.to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if matches!(name, "volta-shim" | "mise" | "aqua-proxy") {
        return true;
    }
    let mut mark = [0; 2];
    let read = std::fs::File::open(real).and_then(|mut file| file.read_exact(&mut mark));
    read.is_ok() && mark == *b"#!"
}

/// Native Codex needs the host beside it; a launcher finds its own.
fn has_host(real: &Path) -> bool {
    let host = real.with_file_name("codex-code-mode-host");
    std::fs::metadata(host).is_ok_and(|info| {
        info.is_file() && info.len() > 0 && info.permissions().mode() & 0o111 != 0
    })
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
}

/// The version of npm's package, which stays where its link or shim is while
/// the package below changes.
fn npm_version(program: &Path, real: &Path) -> Option<String> {
    let beside = |path: &Path| path.parent().map(Path::to_owned).unwrap_or_default();
    [
        beside(program).join("node_modules/@openai/codex/package.json"),
        beside(real).join("../package.json"),
    ]
    .iter()
    .find_map(|manifest| {
        let mut text = String::new();
        let file = std::fs::File::open(manifest).ok()?;
        file.take(PACKAGE_BYTES).read_to_string(&mut text).ok()?;
        let package: Package = serde_json::from_str(&text).ok()?;
        (package.name == "@openai/codex").then_some(package.version)
    })
}

/// `codex-cli x.y.z` and nothing else.
fn version_in(printed: &str) -> Option<String> {
    let version = js::trim(printed).strip_prefix("codex-cli ")?;
    (is_version(version) && !version.contains('-')).then(|| version.to_owned())
}

impl Finder {
    #[must_use]
    pub fn new(
        env: Env,
        managed: PathBuf,
        clock: Arc<dyn Clock>,
        uuids: Arc<dyn UuidSource>,
    ) -> Self {
        Self {
            env,
            managed,
            clock,
            uuids,
            probed: Mutex::default(),
        }
    }

    /// The first `codex` on the server's `PATH`, if it is one that could serve.
    fn look(env: &Env, managed: &Path) -> Option<Seen> {
        let program = find_on_path("codex", env)?;
        let real = program.canonicalize().ok()?;
        let managed = managed
            .canonicalize()
            .unwrap_or_else(|_| managed.to_owned());
        if real != managed && real.starts_with(&managed) {
            return None;
        }
        let launcher = is_launcher(&real);
        if !launcher && !has_host(&real) {
            return None;
        }
        let npm = launcher.then(|| npm_version(&program, &real)).flatten();
        let info = std::fs::metadata(&program).ok()?;
        let fingerprint = format!(
            "{}:{}:{}.{}:{}:{}",
            real.display(),
            info.len(),
            info.mtime(),
            info.mtime_nsec(),
            info.ino(),
            npm.as_deref().unwrap_or_default(),
        );
        Some(Seen {
            program,
            fingerprint,
            lasting: !launcher || npm.is_some(),
        })
    }

    /// Asks the program which Codex it is and whether it has an app server.
    async fn ask(&self, program: &Path) -> Option<String> {
        let command = |args: &[&str]| Command {
            program: program.display().to_string(),
            args: args.iter().map(|it| (*it).to_owned()).collect(),
            env: self.env.clone(),
            cwd: None,
        };
        let says = async |args: &[&str]| {
            let command = command(args);
            run::says(
                &command,
                SAID_BYTES,
                PROBE_TIMEOUT,
                &*self.clock,
                &self.uuids,
            )
            .await
            .ok()
        };
        let asked = async {
            let version = version_in(&says(&["--version"]).await?.printed)?;
            says(&["app-server", "--help"]).await?;
            Some(version)
        };
        clock::timeout(&*self.clock, PROBE_TIMEOUT, asked)
            .await
            .flatten()
    }

    /// `resolveLocal`, but for the rating of the version, which the caller has.
    pub async fn find(&self) -> Option<Local> {
        let (env, managed) = (self.env.clone(), self.managed.clone());
        let seen = tokio::task::spawn_blocking(move || Self::look(&env, &managed));
        let Seen {
            program,
            fingerprint,
            lasting,
        } = seen.await.ok()??;
        let now = self.clock.monotonic();
        let known = {
            let probed = self.probed.lock().unwrap_or_else(PoisonError::into_inner);
            probed
                .get(&program)
                .filter(|it| it.fingerprint == fingerprint)
                .filter(|it| it.until.is_none_or(|until| now < until))
                .map(|it| it.version.clone())
        };
        let version = if let Some(known) = known {
            known
        } else {
            let version = self.ask(&program).await;
            let until = match (&version, lasting) {
                (None, _) => Some(RETRY_AFTER),
                (Some(_), true) => None,
                (Some(_), false) => Some(LAUNCHER_AGE),
            };
            let probe = Probed {
                fingerprint,
                version: version.clone(),
                until: until.map(|age| self.clock.monotonic() + age),
            };
            let mut probed = self.probed.lock().unwrap_or_else(PoisonError::into_inner);
            probed.insert(program.clone(), probe);
            version
        };
        version.map(|version| Local { program, version })
    }
}
