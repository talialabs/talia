//! Installs an agent that is an npm or a PyPI package into a folder of its own,
//! with the `npm` or `uv` of the instance's `PATH`, and remembers where its
//! program is (`ensureGlobalPackage`).
//!
//! What is written lies below `<base>/tools` and the receipts below
//! `<base>/caches/acp-registry/package-installs`. Old versions are left: another
//! server may run them.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use talia_claude::settings::set;
use talia_claude_cli::Env;
use talia_claude_cli::executable::find_on_path;
use talia_contracts_rpc::AcpRegistryOperationErrorReason as Reason;
use talia_prims::{Clock, js};

use crate::command::{MOST_OUTPUT, Run};
use crate::index::{Agent, Kind, Package};
use crate::refusal::Refusal;

const INSTALL: Duration = Duration::from_secs(20 * 60);
const QUERY: Duration = Duration::from_secs(30);
const MOST_MANIFEST: u64 = 1024 * 1024;

/// Where an installed agent is.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub executable: PathBuf,
    /// Goes first on the agent's `PATH`.
    pub bin_directory: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Receipt {
    agent_id: String,
    agent_version: String,
    distribution: String,
    package_spec: String,
    manager_path: String,
    bin_directory: String,
    executable_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    package_root: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    package_version: Option<String>,
}

impl Receipt {
    fn installed(&self) -> Installed {
        Installed {
            executable: PathBuf::from(&self.executable_path),
            bin_directory: PathBuf::from(&self.bin_directory),
        }
    }
}

/// The name and the exact version in a package's spec.
struct Spec {
    name: String,
    version: String,
}

fn spec(kind: Kind, text: &str) -> Spec {
    let at = match kind {
        Kind::Uvx => text.rfind("==").map(|at| (at, 2)),
        _ => None,
    };
    let (at, width) = at.unwrap_or_else(|| (text.rfind('@').unwrap_or(text.len()), 1));
    let version = text.get(at + width..).unwrap_or_default();
    Spec {
        name: text.get(..at).unwrap_or_default().to_owned(),
        version: version
            .strip_prefix(['v', 'V'])
            .unwrap_or(version)
            .to_owned(),
    }
}

/// A file name that is one: letters, digits, `.`, `_` and `-`, not starting
/// with one of the three.
fn is_command_name(name: &str) -> bool {
    name.len() <= 128
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// `package.json`, as far as it is read.
#[derive(Deserialize)]
struct Manifest {
    name: String,
    version: String,
    bin: Value,
}

/// The program of an npm package that is the agent.
fn npm_command(agent: &Agent, package: &str, bin: &Value) -> Option<String> {
    let base = package.rsplit('/').next().unwrap_or(package);
    if bin.is_string() {
        return Some(base.to_owned());
    }
    let entries: IndexMap<&str, &str> = bin
        .as_object()?
        .iter()
        .filter(|(name, _)| is_command_name(name))
        .map(|(name, path)| Some((name.as_str(), path.as_str()?)))
        .collect::<Option<_>>()?;
    let mut names: Vec<&str> = entries.keys().copied().collect();
    names.sort_unstable();
    let first = *names.first()?;
    if names.len() == 1 {
        return Some(first.to_owned());
    }
    if let Some(named) = [base, &agent.id]
        .into_iter()
        .find(|it| entries.contains_key(it))
    {
        return Some(named.to_owned());
    }
    let same = entries
        .values()
        .all(|path| entries.get(first) == Some(path));
    same.then(|| first.to_owned())
}

/// Lower case, with each run of `.`, `_` and `-` as one `-`, as PyPI compares.
fn pypi_name(name: &str) -> String {
    let parts = name.split(['.', '_', '-']);
    let mut all = String::new();
    for (number, part) in parts.enumerate() {
        if number > 0 && !all.ends_with('-') {
            all.push('-');
        }
        all.push_str(&part.to_lowercase());
    }
    all
}

/// Whether `uv tool list` names this package at this version.
fn listed(tools: &str, package: &Spec) -> bool {
    let wanted = pypi_name(&package.name);
    tools.lines().any(|line| {
        let mut words = line.split_whitespace();
        let (Some(name), Some(version)) = (words.next(), words.next()) else {
            return false;
        };
        line.starts_with(name)
            && version.strip_prefix('v') == Some(package.version.as_str())
            && pypi_name(name) == wanted
    })
}

/// `env` with `directory` first on its `PATH`.
pub fn with_first(env: &Env, directory: &Path) -> Env {
    let key = OsString::from("PATH");
    let before = env.get(&key).cloned().unwrap_or_default();
    let mut entries = vec![directory.to_owned()];
    for entry in std::env::split_paths(&before) {
        if !entry.as_os_str().is_empty() && !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    let mut env = env.clone();
    if let Ok(joined) = std::env::join_paths(entries) {
        env.insert(key, joined);
    }
    env
}

/// The folder of the package manager itself, where the `node` it wants lies: of
/// a link to a file of the same name, the file's.
fn manager_folder(manager: &Path) -> PathBuf {
    let own = manager.parent().unwrap_or(manager).to_owned();
    let Ok(target) = std::fs::read_link(manager) else {
        return own;
    };
    let target = own.join(target);
    if target.file_name() != manager.file_name() {
        return own;
    }
    target.parent().map_or(own, Path::to_owned)
}

fn same_path(left: &Path, right: &Path) -> bool {
    let plain = |path: &Path| std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    plain(left) == plain(right)
        || matches!(
            (std::fs::canonicalize(left), std::fs::canonicalize(right)),
            (Ok(left), Ok(right)) if left == right
        )
}

fn failed(message: String) -> Refusal {
    Refusal::new(Reason::InstallFailed, message)
}

/// The version as a folder name (`encodeURIComponent`; the index allows no
/// other character it would change).
pub fn version_folder(version: &str) -> String {
    version.replace('+', "%2B")
}

pub struct Packages {
    /// `<base>/tools`
    tools: PathBuf,
    receipts: PathBuf,
    clock: Arc<dyn Clock>,
    /// One install of an agent at a time.
    permits: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

/// One install under way.
struct Install<'a> {
    agent: &'a Agent,
    kind: Kind,
    text: &'a str,
    spec: Spec,
    manager: PathBuf,
    /// Its own folder below the tools.
    root: PathBuf,
    env: Env,
}

impl Install<'_> {
    fn bin_directory(&self) -> PathBuf {
        self.root.join("bin")
    }

    async fn ask(&self, clock: &dyn Clock, args: &[&str]) -> Result<String, Refusal> {
        let run = Run {
            program: &self.manager,
            args,
            env: &self.env,
            timeout: QUERY,
            most_output: MOST_OUTPUT,
            too_much: Reason::InstallFailed,
        };
        run.output(clock).await
    }

    /// The one path the manager answered with.
    async fn path(&self, clock: &dyn Clock, args: &[&str]) -> Result<PathBuf, Refusal> {
        let output = self.ask(clock, args).await?;
        let mut lines = output.lines().map(js::trim).filter(|line| !line.is_empty());
        match (lines.next(), lines.next()) {
            (Some(line), None) if Path::new(line).is_absolute() => Ok(PathBuf::from(line)),
            _ => Err(failed(format!(
                "ACP Registry package manager '{}' returned an invalid global path.",
                self.manager.display()
            ))),
        }
    }

    fn receipt(&self, executable: &Path, bin: &Path, package_root: Option<&Path>) -> Receipt {
        let text = |path: &Path| path.display().to_string();
        Receipt {
            agent_id: self.agent.id.clone(),
            agent_version: self.agent.version.clone(),
            distribution: self.kind.name().to_owned(),
            package_spec: self.text.to_owned(),
            manager_path: text(&self.manager),
            bin_directory: text(bin),
            executable_path: text(executable),
            package_root: package_root.map(text),
            package_version: Some(self.spec.version.clone()),
        }
    }

    fn manifest(&self, package_root: &Path) -> Option<Manifest> {
        let file = package_root.join("package.json");
        if std::fs::metadata(&file).ok()?.len() > MOST_MANIFEST {
            return None;
        }
        let manifest: Manifest = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
        (manifest.name == self.spec.name && manifest.version == self.spec.version)
            .then_some(manifest)
    }

    /// What npm has installed in the folder, if it is what is asked for.
    async fn find_npm(&self, clock: &dyn Clock) -> Result<Option<Receipt>, Refusal> {
        let prefix = self.root.display().to_string();
        let global = self
            .path(clock, &["root", "--global", "--prefix", &prefix])
            .await?;
        let answered = self
            .path(clock, &["prefix", "--global", "--prefix", &prefix])
            .await?;
        if !same_path(&answered, &self.root) {
            return Err(failed(format!(
                "'{}' reported global prefix {} instead of T3's managed prefix {prefix}. It may be a shim that ignores --prefix; put a real npm first on PATH.",
                self.manager.display(),
                answered.display()
            )));
        }
        let mut package_root = global;
        package_root.extend(self.spec.name.split('/'));
        let Some(manifest) = self.manifest(&package_root) else {
            return Ok(None);
        };
        let Some(name) = npm_command(self.agent, &self.spec.name, &manifest.bin) else {
            return Ok(None);
        };
        let bin = answered.join("bin");
        let executable = find_on_path(&bin.join(name).display().to_string(), &self.env);
        Ok(executable.map(|executable| self.receipt(&executable, &bin, Some(&package_root))))
    }

    async fn find_uv(&self, clock: &dyn Clock) -> Result<Option<Receipt>, Refusal> {
        if !listed(&self.ask(clock, &["tool", "list"]).await?, &self.spec) {
            return Ok(None);
        }
        let bin = self.path(clock, &["tool", "dir", "--bin"]).await?;
        let mut there = self.env.clone();
        set(&mut there, "PATH", bin.display().to_string());
        let unscoped = self.spec.name.rsplit('/').next().unwrap_or_default();
        let names = [
            self.agent.id.as_str(),
            unscoped,
            unscoped.strip_suffix("-acp").unwrap_or(unscoped),
        ];
        let executable = names
            .into_iter()
            .filter(|name| is_command_name(name))
            .find_map(|name| find_on_path(name, &there));
        Ok(executable.map(|executable| self.receipt(&executable, &bin, None)))
    }

    async fn find(&self, clock: &dyn Clock) -> Result<Option<Receipt>, Refusal> {
        match self.kind {
            Kind::Uvx => self.find_uv(clock).await,
            _ => self.find_npm(clock).await,
        }
    }
}

impl Packages {
    #[must_use]
    pub fn new(base: &Path, clock: Arc<dyn Clock>) -> Self {
        Self {
            tools: base.join("tools"),
            receipts: base.join("caches/acp-registry/package-installs"),
            clock,
            permits: Mutex::default(),
        }
    }

    fn receipt_file(&self, install: &Install<'_>) -> PathBuf {
        let key = format!("{}\0{}", install.kind.name(), install.manager.display());
        let digest = Sha256::digest(key.as_bytes());
        let short: String = digest
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.receipts
            .join(format!("{}-{short}.json", install.agent.id))
    }

    /// What was noted of an earlier install that still holds.
    fn noted(&self, install: &Install<'_>) -> Option<Receipt> {
        let text = std::fs::read(self.receipt_file(install)).ok()?;
        let receipt: Receipt = serde_json::from_slice(&text).ok()?;
        let executable = Path::new(&receipt.executable_path);
        let holds = receipt.agent_id == install.agent.id
            && receipt.agent_version == install.agent.version
            && receipt.distribution == install.kind.name()
            && receipt.package_spec == install.text
            && Path::new(&receipt.manager_path) == install.manager
            && Path::new(&receipt.bin_directory) == install.bin_directory()
            && executable.parent() == Some(Path::new(&receipt.bin_directory))
            && executable.exists();
        if !holds {
            return None;
        }
        if install.kind == Kind::Npx {
            let root = receipt.package_root.as_deref()?;
            install.manifest(Path::new(root))?;
            if receipt.package_version.as_deref() != Some(install.spec.version.as_str()) {
                return None;
            }
        }
        Some(receipt)
    }

    fn note(&self, install: &Install<'_>, receipt: &Receipt) -> Result<(), Refusal> {
        let written = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.receipts)?;
            let mut beside = tempfile::NamedTempFile::new_in(&self.receipts)?;
            let text = talia_json::to_string(receipt)?;
            std::io::Write::write_all(&mut beside, format!("{text}\n").as_bytes())?;
            beside.persist(self.receipt_file(install))?;
            Ok(())
        };
        written().map_err(|_| {
            failed("Could not record the globally installed ACP Registry command.".to_owned())
        })
    }

    fn permit(&self, agent: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut permits = self.permits.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(permits.entry(agent.to_owned()).or_default())
    }

    /// The agent's program from the package `package`, installed now if it is
    /// not there. `env` is the instance's.
    pub async fn ensure(
        &self,
        agent: &Agent,
        kind: Kind,
        package: &Package,
        env: &Env,
    ) -> Result<Installed, Refusal> {
        let permit = self.permit(&agent.id);
        let _one = permit.lock().await;
        let manager_name = kind.manager().unwrap_or_default();
        let manager = find_on_path(manager_name, env).ok_or_else(|| {
            Refusal::new(
                Reason::RunnerUnavailable,
                format!(
                    "ACP Registry agent {} requires '{manager_name}', but it is not available on this environment's PATH.",
                    agent.id
                ),
            )
        })?;
        let folder = if kind == Kind::Npx { "npm" } else { "python" };
        let root = self
            .tools
            .join(&agent.id)
            .join(version_folder(&agent.version))
            .join(folder);
        let mut own = env.clone();
        if kind == Kind::Npx {
            set(&mut own, "npm_config_prefix", root.display().to_string());
        } else {
            set(&mut own, "UV_TOOL_DIR", root.display().to_string());
            set(
                &mut own,
                "UV_TOOL_BIN_DIR",
                root.join("bin").display().to_string(),
            );
        }
        let install = Install {
            agent,
            kind,
            text: &package.spec,
            spec: spec(kind, &package.spec),
            manager,
            root,
            env: own,
        };
        let noted = self.noted(&install);
        if let (Some(receipt), Kind::Npx) = (&noted, kind) {
            return Ok(receipt.installed());
        }
        std::fs::create_dir_all(&install.root).map_err(|_| {
            failed(format!(
                "Could not create the managed install directory for {}.",
                agent.id
            ))
        })?;
        // uv keeps its own account of what is there, which may have changed.
        if let Some(found) = install.find(&*self.clock).await? {
            if noted.is_none() {
                self.note(&install, &found)?;
            }
            return Ok(found.installed());
        }

        let with_manager = with_first(&install.env, &manager_folder(&install.manager));
        let prefix = install.root.display().to_string();
        let args: &[&str] = match kind {
            Kind::Npx => &["install", "--global", &package.spec, "--prefix", &prefix],
            _ => &["tool", "install", "--force", &package.spec],
        };
        let run = Run {
            program: &install.manager,
            args,
            env: &with_manager,
            timeout: INSTALL,
            most_output: MOST_OUTPUT,
            too_much: Reason::InstallFailed,
        };
        run.output(&*self.clock).await?;
        let installed = install.find(&*self.clock).await?.ok_or_else(|| {
            failed(format!(
                "ACP Registry installed {}, but could not resolve its global command.",
                package.spec
            ))
        })?;
        self.note(&install, &installed)?;
        Ok(installed.installed())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn agent(id: &str) -> Agent {
        Agent {
            id: id.to_owned(),
            name: id.to_owned(),
            version: "1.0.0".to_owned(),
            description: String::new(),
            authors: Vec::new(),
            license: None,
            website: None,
            repository: None,
            icon: None,
            binary: IndexMap::new(),
            npx: None,
            uvx: None,
        }
    }

    #[test]
    fn a_spec_names_its_package_and_version() {
        let read = |kind, text| {
            let spec = spec(kind, text);
            (spec.name, spec.version)
        };
        let pair = |name: &str, version: &str| (name.to_owned(), version.to_owned());
        assert_eq!(
            read(Kind::Npx, "@scope/agent@v1.2.3"),
            pair("@scope/agent", "1.2.3")
        );
        assert_eq!(read(Kind::Uvx, "agent==1.2.3"), pair("agent", "1.2.3"));
        assert_eq!(read(Kind::Uvx, "agent@1.2.3"), pair("agent", "1.2.3"));
    }

    #[test]
    fn the_program_of_a_package_is_the_one_named_for_it() {
        let one = agent("the-agent");
        let named = |bin: Value| npm_command(&one, "@scope/pkg", &bin);
        assert_eq!(named(json!("cli.js")).as_deref(), Some("pkg"));
        assert_eq!(named(json!({"only": "a.js"})).as_deref(), Some("only"));
        assert_eq!(
            named(json!({"z": "a.js", "pkg": "b.js"})).as_deref(),
            Some("pkg")
        );
        assert_eq!(
            named(json!({"z": "a.js", "the-agent": "b.js"})).as_deref(),
            Some("the-agent")
        );
        assert_eq!(
            named(json!({"b": "a.js", "a": "a.js"})).as_deref(),
            Some("a")
        );
        assert_eq!(named(json!({"b": "b.js", "a": "a.js"})), None);
        assert_eq!(named(json!({"../escape": "a.js"})), None);
        assert_eq!(named(json!(1)), None);
    }

    #[test]
    fn uv_names_a_tool_as_pypi_compares_names() {
        let wanted = Spec {
            name: "My_Agent.tool".to_owned(),
            version: "1.0.0".to_owned(),
        };
        assert!(listed(
            "other v1.0.0\nmy-agent--tool v1.0.0\n- my-agent\n",
            &wanted
        ));
        assert!(!listed("my-agent-tool v1.0.1\n", &wanted));
        assert!(!listed("  my-agent-tool v1.0.0\n", &wanted));
    }
}
