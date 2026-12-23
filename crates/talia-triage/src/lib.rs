//! "Triage an issue" (`server.prepareTriage`, upstream's `triage/`): the server
//! writes what an agent needs to look into a broken install, starts a copy of
//! its own source, and answers with the text the new thread opens with.
//! `talia triage` writes the same files for an agent in a terminal
//! ([`write_terminal_session`]), with no server and no clone.

mod context;
mod source;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::{Value, json};
use talia_app::{
    EnvironmentCapabilities, Feature, Need, Phase, Registry, RpcError, RpcRequest, ServerOptions,
    Want,
};
use talia_contracts_rpc::ServerPrepareTriageInput;
use talia_git::Env as Variables;
use talia_kernel::{Env, FolderInUse, TerminalActivity};
use talia_prims::{Clock, DateTimeUtc};
use tokio_util::sync::CancellationToken;

use crate::context::{Entry, Facts, REPOSITORY, describe_client, render};
use crate::source::{Clones, Others, built_commit, staging_of};

/// The file the web app looks for to know a draft is a triage one.
const PROMPT_FILE: &str = "triage-playbook.md";
const PLAYBOOK: &str = include_str!("playbook.md");

/// The source cache the playbook clones into, one folder per commit.
fn source_dir(base_dir: &Path) -> PathBuf {
    base_dir.join("source")
}

/// `serializeComposerFileLink` for the absolute path of the prompt file, whose
/// name needs no escaping.
fn file_link(path: &Path) -> Option<String> {
    let encoded = talia_prims::js::encode_uri(&path.to_string_lossy()).ok()?;
    let destination = encoded
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('&', "%26")
        .replace('#', "%23")
        .replace('?', "%3F")
        .replace('\\', "%5C");
    Some(format!("[{PROMPT_FILE}]({destination})"))
}

/// The session's folder name: the time without what a file name cannot have.
fn session_name(iso: &str) -> String {
    iso.replace(':', "-").replacen('.', "-", 1)
}

fn seed_prompt(context_file: &Path, entry: &Entry<'_>) -> String {
    let (from, start) = match entry {
        Entry::App { .. } => (
            "from the web app",
            "Follow the playbook below. The message that sent you here may already describe what went wrong; if it does not, start by asking.",
        ),
        Entry::Cli { .. } => (
            "with `talia triage`",
            "Follow the playbook below, starting by asking the user what went wrong.",
        ),
    };
    format!(
        "A talia user is having a problem with their install and started this session {from}.\n\n\
         Machine facts (versions, OS, paths, server liveness) are in the triage context file:\n\n    {}\n\n\
         {start}\n\n---\n\n{PLAYBOOK}",
        context_file.display()
    )
}

/// The `VERSION` of the package the program is in.
fn package_version() -> Option<String> {
    let program = std::env::current_exe().and_then(|program| program.canonicalize());
    std::fs::read_to_string(program.ok()?.with_file_name("VERSION")).ok()
}

/// The commit the package of this program was built from, when it says.
#[must_use]
pub fn package_commit() -> Option<String> {
    package_version().as_deref().and_then(built_commit)
}

/// What the context file calls the build whose `VERSION` this is.
fn build_name(commit: Option<&str>) -> String {
    match commit {
        Some(commit) => format!("talia {commit}"),
        None => "talia, not from a package".to_owned(),
    }
}

/// The files of one session.
pub struct Session {
    pub directory: PathBuf,
    pub context_file: PathBuf,
    pub prompt_file: PathBuf,
}

/// Writes `context.md` and the playbook into a new `<state>/triage/<time>`.
async fn write_session(state_dir: &Path, facts: Facts<'_>) -> std::io::Result<Session> {
    let directory = state_dir
        .join("triage")
        .join(session_name(facts.generated_at));
    let context_file = directory.join("context.md");
    let prompt_file = directory.join(PROMPT_FILE);
    let context = render(&facts);
    tokio::fs::create_dir_all(&directory).await?;
    tokio::fs::write(&context_file, context).await?;
    tokio::fs::write(&prompt_file, seed_prompt(&context_file, &facts.entry)).await?;
    Ok(Session {
        directory,
        context_file,
        prompt_file,
    })
}

/// The session of an agent that runs in a terminal (`talia triage`): `server`
/// says what became of the server on this data.
///
/// # Errors
///
/// When the files cannot be written.
pub async fn write_terminal_session(
    base_dir: &Path,
    state_dir: &Path,
    server: &str,
    clock: &dyn Clock,
) -> std::io::Result<Session> {
    let commit = package_commit();
    let generated_at = DateTimeUtc::now(clock).format_iso();
    let facts = Facts {
        generated_at: &generated_at,
        entry: Entry::Cli {
            build: &build_name(commit.as_deref()),
        },
        os: &machine(),
        server,
        source: None,
        state_dir,
        source_dir: &source_dir(base_dir),
    };
    write_session(state_dir, facts).await
}

/// `buildTriageLaunchPrompt`: the one argument an agent in a terminal gets.
#[must_use]
pub fn launch_prompt(prompt_file: &Path) -> String {
    format!(
        "Read the file \"{}\" and follow its instructions exactly: it is your talia triage playbook, and it starts with asking the user what went wrong.",
        prompt_file.display()
    )
}

/// `process.platform`, `process.arch` and the kernel's release.
fn machine() -> String {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    match std::fs::read_to_string("/proc/sys/kernel/osrelease") {
        Ok(release) => format!("{platform} {arch} ({})", release.trim()),
        Err(_) => format!("{platform} {arch}"),
    }
}

/// Where the source comes from and what this build of the server is.
#[derive(Clone)]
pub struct TriageFeature {
    pub repository: String,
    /// The `VERSION` of the package the program is in.
    pub version: Option<String>,
    /// The variables git gets.
    pub variables: Variables,
}

impl Default for TriageFeature {
    fn default() -> Self {
        Self {
            repository: REPOSITORY.to_owned(),
            version: package_version(),
            variables: std::env::vars_os().collect(),
        }
    }
}

/// What one server prepares sessions with.
pub struct Triage {
    env: Need<Env>,
    options: Need<ServerOptions>,
    clones: OnceLock<Clones>,
    feature: TriageFeature,
    others: Others,
    stop: CancellationToken,
}

impl Triage {
    #[must_use]
    pub fn new(env: Need<Env>, options: Need<ServerOptions>, feature: TriageFeature) -> Self {
        Self {
            env,
            options,
            clones: OnceLock::new(),
            feature,
            others: Others::default(),
            stop: CancellationToken::new(),
        }
    }

    /// Who says whether an old source clone is still wanted. Without this,
    /// none is deleted.
    #[must_use]
    pub fn in_use_by(
        mut self,
        users: Want<dyn FolderInUse>,
        terminals: Want<dyn TerminalActivity>,
    ) -> Self {
        self.others = Others { users, terminals };
        self
    }

    fn clones(&self) -> &Clones {
        self.clones.get_or_init(|| {
            Clones::new(
                self.feature.repository.clone(),
                self.feature.variables.clone(),
                Arc::clone(&self.env.get().clock),
                Arc::clone(&self.env.get().uuids),
                self.others.clone(),
                self.stop.clone(),
            )
        })
    }

    /// Waits for the clones that are running.
    pub async fn drain(&self) {
        if let Some(clones) = self.clones.get() {
            clones.drain().await;
        }
    }

    /// Ends the clones that are running and waits for them.
    pub async fn stop(&self) {
        self.stop.cancel();
        self.drain().await;
    }

    /// Writes a session's files, starts the source clone if there is none, and
    /// answers `{prompt}`, the text the new thread opens with.
    ///
    /// # Errors
    ///
    /// When the files cannot be written. A source that cannot be had is said in
    /// the context file instead.
    pub async fn prepare(&self, input: ServerPrepareTriageInput) -> std::io::Result<Value> {
        let options = self.options.get();
        let source_dir = source_dir(&options.base_dir);
        let commit = self.feature.version.as_deref().and_then(built_commit);
        let source = self.clones().locate(&source_dir, commit.as_deref()).await;
        let generated_at = DateTimeUtc::now(self.env.get().clock.as_ref()).format_iso();
        let facts = Facts {
            generated_at: &generated_at,
            entry: Entry::App {
                client: &describe_client(&input.client),
            },
            os: &machine(),
            server: &format!(
                "running (pid {}, {}); this session runs inside it",
                std::process::id(),
                build_name(commit.as_deref())
            ),
            source: Some(&source),
            state_dir: &options.state_dir,
            source_dir: &source_dir,
        };
        let session = write_session(&options.state_dir, facts).await?;
        let link = file_link(&session.prompt_file)
            .ok_or_else(|| std::io::Error::other("the path cannot be written as a link"))?;
        Ok(json!({ "prompt": format!("Read {link} and follow it. ") }))
    }
}

impl Feature for TriageFeature {
    fn name(&self) -> &'static str {
        "triage"
    }

    fn register(&self, app: &mut Registry) {
        app.slot::<EnvironmentCapabilities>().announce(&["triage"]);
        let triage =
            Triage::new(app.needs(), app.needs(), self.clone()).in_use_by(app.wants(), app.wants());
        let triage = Arc::new(triage);

        // Clones a server before this one left half made or half deleted.
        let options = app.needs::<ServerOptions>();
        app.on_start(Phase::Background, move |_| {
            let staging = staging_of(&source_dir(&options.get().base_dir));
            async move {
                match tokio::fs::remove_dir_all(&staging).await {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        tracing::warn!(%error, path = %staging.display(), "could not remove half-done clones");
                    }
                    _ => {}
                }
                Ok(())
            }
        });

        let stopping = Arc::clone(&triage);
        app.on_stop(move || {
            let triage = Arc::clone(&stopping);
            async move {
                triage.stop().await;
                Ok(())
            }
        });

        app.unary("server.prepareTriage", move |request: RpcRequest| {
            let triage = Arc::clone(&triage);
            async move {
                let input: ServerPrepareTriageInput = serde_json::from_value(request.payload)
                    .map_err(|error| RpcError::Die(format!("Invalid triage request: {error}")))?;
                triage.prepare(input).await.map_err(|error| {
                    tracing::warn!(%error, "could not write the triage session files");
                    RpcError::Fail(json!({ "_tag": "ServerPrepareTriageError" }))
                })
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str) -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/upstream")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn folders_clients_and_links_are_written_as_upstream_writes_them() {
        let clients = read("cases.json")["clients"].clone();
        let folders = read("expected/prepare.json");
        assert_eq!(folders.as_array().unwrap().len(), 8);
        for folder in folders.as_array().unwrap() {
            for (call, client) in folder["calls"]
                .as_array()
                .unwrap()
                .iter()
                .zip(clients.as_array().unwrap())
            {
                let session = session_name("2026-01-02T03:04:05.060Z");
                assert_eq!(call["session"], session.as_str());
                let client = serde_json::from_value(client.clone()).unwrap();
                assert!(
                    call["startedFrom"].as_str().unwrap().starts_with(&format!(
                        "- Started from: {} (the client",
                        describe_client(&client)
                    )),
                    "{}",
                    call["startedFrom"]
                );
                let file = Path::new(call["stateDir"].as_str().unwrap())
                    .join("triage")
                    .join(session)
                    .join(PROMPT_FILE);
                let link = file_link(&file).unwrap();
                assert_eq!(call["prompt"], format!("Read {link} and follow it. "));
            }
        }
    }
}
