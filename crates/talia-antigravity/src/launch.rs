//! How `agy acp` is started: its private profile and its environment
//! (`antigravityAuthSupport.ts`).

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use talia_acp::js::Object;
use talia_claude::launch::expand_home;
use talia_claude::settings::{Variable, set, var};
use talia_claude_cli::executable::find_on_path;
use talia_claude_cli::{Command, Env};
use talia_prims::Clock;
use talia_prims::js::trim;

use crate::links;
use crate::managed::{self, Lease, Probed, Runtimes};

/// Folder below the profile; `agy` joins it to `--gemini-dir`.
pub(crate) const APP_DATA: &str = "antigravity-acp";

const NOT_INSTALLED: &str = "Antigravity ACP runtime is not installed. Install it in this environment's provider settings or set a custom ACP executable path. The Antigravity app, IDE, and CLI are separate installations.";
const NOT_THERE: &str =
    "The custom Antigravity executable is missing or not executable, or it is not the agy CLI.";

/// Variables of this server that would change which account or profile is used.
const REMOVED: [&str; 19] = [
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_PROJECT",
    "GOOGLE_CLOUD_LOCATION",
    "GOOGLE_CLOUD_QUOTA_PROJECT",
    "GOOGLE_GENAI_USE_VERTEXAI",
    "GCLOUD_PROJECT",
    "CLOUDSDK_CORE_PROJECT",
    "AGY_ACP_CCPA_PROJECT",
    "AGY_ACP_ENABLE_OAUTH",
    "GEMINI_HOME",
    "AGY_ACP_FORCE_FILE_STORAGE",
    "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
    "AGY_CLI_DISABLE_AUTO_UPDATE",
    "BROWSER",
    "PYTHONUNBUFFERED",
    "ELECTRON_RUN_AS_NODE",
    "CHROME_CRASHPAD_PIPE_NAME",
];

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    binary_path: Option<String>,
    auth_method: Option<String>,
    api_key: Option<String>,
    gcp_project: Option<String>,
    gcp_location: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    enabled: Option<bool>,
    #[serde(rename = "usageAccess")]
    usage_access: Option<String>,
    environment: Option<Vec<Variable>>,
    config: Option<Config>,
}

/// The server's own runtime as an instance sees it.
#[derive(Clone)]
struct Runtime {
    directory: PathBuf,
    runtimes: Arc<Runtimes>,
    /// What a probe of an `agy` on PATH is timed by.
    clock: Arc<dyn Clock>,
}

/// One instance: its settings, environment and profile.
#[derive(Clone)]
pub struct Instance {
    pub enabled: bool,
    /// The person lets the account's limits be read (`usageAccess`).
    usage_access: bool,
    pub binary: String,
    pub auth_method: String,
    api_key: String,
    gcp_project: String,
    gcp_location: String,
    env: Env,
    /// The home `agy` sees.
    pub(crate) home: PathBuf,
    pub profile: PathBuf,
    /// The runtime the server installs, where it can.
    runtime: Option<Runtime>,
}

/// `withVendorCliInstallPath`: where the vendors' install scripts put a CLI,
/// which is not on the PATH of a server that already runs.
pub fn add_install_path(env: &mut Env, home: &Path) {
    let Some(path) = var(env, "PATH").map(str::to_owned) else {
        return;
    };
    let home = var(env, "HOME")
        .map(trim)
        .filter(|home| !home.is_empty())
        .map_or_else(|| home.display().to_string(), str::to_owned);
    let install = format!("{home}/.local/bin");
    let same = |entry: &str| entry.trim_end_matches(['/', '\\']) == install.trim_end_matches('/');
    if !path.split(':').any(same) {
        set(env, "PATH", format!("{path}:{install}"));
    }
}

impl Instance {
    pub fn read(
        id: &str,
        entry: &Value,
        host: &Env,
        home: &Path,
        state_dir: &Path,
    ) -> Result<Self, serde_json::Error> {
        let entry = if entry.is_null() {
            Entry::default()
        } else {
            Entry::deserialize(entry)?
        };
        let config = entry.config.unwrap_or_default();
        let trimmed = |text: Option<String>| trim(text.as_deref().unwrap_or("")).to_owned();
        let mut env = host.clone();
        let switch = OsStr::new(talia_agent_scope::SWITCH);
        if env
            .get(switch)
            .is_some_and(|it| !talia_agent_scope::is_passed_on(it.as_ref()))
        {
            env.remove(switch);
        }
        for variable in entry.environment.unwrap_or_default() {
            match variable.value {
                Some(value) => set(&mut env, &variable.name, value),
                None => {
                    env.remove(OsStr::new(&variable.name));
                }
            }
        }
        add_install_path(&mut env, home);
        let home = var(&env, "HOME")
            .filter(|home| !home.is_empty())
            .map_or(home.into(), PathBuf::from);
        let method = trimmed(config.auth_method);
        Ok(Self {
            enabled: entry.enabled.unwrap_or(false),
            usage_access: entry.usage_access.as_deref() == Some("allowed"),
            binary: expand_home(&trimmed(config.binary_path), &home),
            auth_method: if method.is_empty() {
                "oauth-personal".to_owned()
            } else {
                method
            },
            api_key: trimmed(config.api_key),
            gcp_project: trimmed(config.gcp_project),
            gcp_location: trimmed(config.gcp_location),
            env,
            home,
            profile: profile_of(state_dir, id),
            runtime: None,
        })
    }

    /// With the folder of the server's own runtime and what is known of it.
    #[must_use]
    pub fn with_runtime(
        mut self,
        directory: PathBuf,
        runtimes: Arc<Runtimes>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        self.runtime = Some(Runtime {
            directory,
            runtimes,
            clock,
        });
        self
    }

    /// What a probe of the `agy`s on PATH needs, if they are to be probed: the
    /// settings name no program.
    pub(crate) fn probing(&self) -> Option<(&Runtimes, &dyn Clock)> {
        let runtime = self.runtime.as_ref().filter(|_| self.binary.is_empty())?;
        Some((&runtime.runtimes, &*runtime.clock))
    }

    /// Every `agy` on PATH that could be run, in PATH's order. None of the
    /// server's own releases is one (`resolvePath`).
    pub(crate) fn candidates(&self) -> Vec<PathBuf> {
        let Some(path) = self.env.get(OsStr::new("PATH")) else {
            return Vec::new();
        };
        let own = self.runtime.as_ref();
        let own = own.and_then(|runtime| runtime.directory.canonicalize().ok());
        let mut found = Vec::new();
        for mut directory in std::env::split_paths(path) {
            if directory.as_os_str().is_empty() {
                directory.push(".");
            }
            let candidate = directory.join("agy");
            let Some(candidate) = candidate
                .to_str()
                .and_then(|it| find_on_path(it, &self.env))
            else {
                continue;
            };
            let Ok(real) = candidate.canonicalize() else {
                continue;
            };
            let is_own = own.as_ref().is_some_and(|own| real.starts_with(own));
            if !is_own && !found.contains(&candidate) {
                found.push(candidate);
            }
        }
        found
    }

    /// Whether the program is one of the server's own releases.
    #[must_use]
    pub fn is_download(&self, program: &Path) -> bool {
        let own = self.runtime.as_ref();
        let own = own.and_then(|runtime| runtime.directory.canonicalize().ok());
        own.is_some_and(|own| {
            program
                .canonicalize()
                .is_ok_and(|real| real.starts_with(own))
        })
    }

    /// Whether the program is an `agy` on PATH that serves, so that there is
    /// nothing to install (`pathCompatible`).
    #[must_use]
    pub fn serves_from_path(&self, program: &Path) -> bool {
        self.probing()
            .is_some_and(|(runtimes, _)| runtimes.noted(program) == Some(Probed::Serves))
    }

    /// `antigravityAuthUsesBrowser`: with an account of Google's, rather than
    /// with a key that the settings have.
    pub fn uses_browser(&self) -> bool {
        matches!(
            self.auth_method.as_str(),
            "oauth-personal" | "oauth-business"
        )
    }

    /// `antigravityAuthLabel`
    pub fn auth_label(&self) -> &'static str {
        match self.auth_method.as_str() {
            "oauth-business" => "Gemini Enterprise",
            "gemini-api-key" => "Gemini API key",
            "agent-platform" => "Agent Platform",
            _ => "Google account",
        }
    }

    /// Whether the account's limits may be read. A key or an Agent Platform
    /// has no login to open, so they never ask.
    #[must_use]
    pub fn may_read_usage(&self) -> bool {
        self.usage_access || !self.uses_browser()
    }

    pub(crate) fn variable(&self, name: &str) -> Option<&str> {
        var(&self.env, name)
    }

    /// `antigravityUsageEnvironment`: `agy usage` ignores `GEMINI_HOME` and
    /// reads its login below `home`, where a copy of it lies.
    pub(crate) fn usage_environment(&self, home: &Path) -> Env {
        let mut env = self.env.clone();
        env.retain(|name, _| {
            let name = name.to_string_lossy().to_ascii_uppercase();
            !REMOVED.contains(&name.as_str())
        });
        // A check that runs by itself must not open a browser on this machine.
        for name in ["DISPLAY", "WAYLAND_DISPLAY"] {
            env.remove(OsStr::new(name));
        }
        if !self.env.contains_key(OsStr::new("SSL_CERT_FILE"))
            && !self.env.contains_key(OsStr::new("SSL_CERT_DIR"))
            && let Some(bundle) = certificates(&self.env)
        {
            set(&mut env, "SSL_CERT_FILE", bundle);
        }
        // A shim of mise looks for its tools below HOME.
        let set_or = |name: &str| var(&self.env, name).filter(|it| !it.is_empty());
        if let Some(real) = set_or("HOME") {
            for (name, base, below) in [
                ("MISE_CONFIG_DIR", "XDG_CONFIG_HOME", ".config"),
                ("MISE_DATA_DIR", "XDG_DATA_HOME", ".local/share"),
            ] {
                let folder = set_or(name).map_or_else(
                    || {
                        let base = set_or(base);
                        let base = base.map_or_else(|| format!("{real}/{below}"), str::to_owned);
                        format!("{base}/mise")
                    },
                    str::to_owned,
                );
                set(&mut env, name, folder);
            }
        }
        let home = home.display().to_string();
        set(&mut env, "HOME", home.as_str());
        set(&mut env, "USERPROFILE", home);
        set(&mut env, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
        let ssh = set_or("SSH_CONNECTION").unwrap_or("127.0.0.1 0 127.0.0.1 0");
        set(&mut env, "SSH_CONNECTION", ssh);
        set(&mut env, "AGY_ACP_FORCE_FILE_STORAGE", "1");
        set(&mut env, "AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        env
    }

    /// What the settings lack for their way to sign in.
    pub fn issue(&self) -> Option<&'static str> {
        let project = !self.gcp_project.is_empty() && !self.gcp_location.is_empty();
        let key = !self.api_key.is_empty();
        match self.auth_method.as_str() {
            "oauth-business" if !project => Some(
                "Gemini Enterprise needs a GCP project and location in the Antigravity provider settings.",
            ),
            "gemini-api-key" if !key => {
                Some("Enter a Gemini API key in the Antigravity provider settings.")
            }
            "agent-platform" if !key && !project => Some(
                "Agent Platform needs an API key, or a GCP project and location, in the Antigravity provider settings.",
            ),
            _ => None,
        }
    }

    /// The program to run (`resolve`): an `agy` on PATH that serves, else the
    /// server's own, else one on PATH that is too old or did not say what it
    /// is. What is known of those on PATH is from [`Instance::probe_path`].
    ///
    /// # Errors
    /// Why there is none.
    pub fn executable(&self) -> Result<PathBuf, String> {
        if self.binary.is_empty() {
            return self.path_or_own();
        }
        let found = find_on_path(&self.binary, &self.env).ok_or_else(|| NOT_THERE.to_owned())?;
        let is_agy = |path: &Path| {
            let name = path
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or("")
                .to_lowercase();
            matches!(name.as_str(), "agy" | "antigravity")
        };
        let real = found.canonicalize();
        let known = is_agy(&found) || real.is_ok_and(|real| is_agy(&real));
        known.then_some(found).ok_or_else(|| NOT_THERE.to_owned())
    }

    fn path_or_own(&self) -> Result<PathBuf, String> {
        let candidates = self.candidates();
        let noted = |program: &Path| {
            let runtime = self.runtime.as_ref()?;
            runtime.runtimes.noted(program)
        };
        let is = |probed| candidates.iter().find(|it| noted(it) == Some(probed));
        if let Some(serves) = is(Probed::Serves) {
            return Ok(serves.clone());
        }
        if let Some(runtime) = &self.runtime
            && let Some(release) =
                managed::active(&runtime.directory).map_err(|error| error.to_string())?
        {
            return Ok(release.executable);
        }
        is(Probed::TooOld)
            .or(candidates.first())
            .cloned()
            .ok_or_else(|| NOT_INSTALLED.to_owned())
    }

    fn environment(&self, extra: &[(String, String)]) -> Env {
        let mut env = self.env.clone();
        for (name, value) in extra {
            set(&mut env, name, value.as_str());
        }
        for name in REMOVED {
            env.remove(OsStr::new(name));
        }
        match self.auth_method.as_str() {
            "gemini-api-key" => set(&mut env, "GEMINI_API_KEY", self.api_key.as_str()),
            "agent-platform" if !self.api_key.is_empty() => {
                set(&mut env, "GOOGLE_API_KEY", self.api_key.as_str());
            }
            // Keeps the sign-in in the profile, not in the keyring all profiles share.
            "oauth-personal" => {
                if var(&env, "SSH_CONNECTION").is_none_or(str::is_empty) {
                    set(&mut env, "SSH_CONNECTION", "127.0.0.1 0 127.0.0.1 0");
                }
                set(&mut env, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");
            }
            _ => {}
        }
        if var(&env, "SSL_CERT_FILE").is_none()
            && var(&env, "SSL_CERT_DIR").is_none()
            && let Some(bundle) = certificates(&env)
        {
            set(&mut env, "SSL_CERT_FILE", bundle);
        }
        set(&mut env, "GEMINI_HOME", self.profile.display().to_string());
        set(&mut env, "AGY_ACP_FORCE_FILE_STORAGE", "1");
        set(&mut env, "AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        set(&mut env, "BROWSER", links::browser());
        set(&mut env, "PYTHONUNBUFFERED", "1");
        env
    }

    /// Prepares the profile and says how to start the agent. Reads and writes
    /// files. `log`: the name of the agent's own log, in the profile. A release
    /// of the server's own stays while the lease is kept: keep it until the
    /// agent runs.
    pub fn command(
        &self,
        cwd: &Path,
        extra: &[(String, String)],
        log: Option<&str>,
    ) -> Result<(Command, Option<Lease>), String> {
        if let Some(issue) = self.issue() {
            return Err(issue.to_owned());
        }
        let (program, lease) = {
            let runtimes = self.runtime.as_ref().map(|runtime| &runtime.runtimes);
            let _gate = runtimes.map(|runtimes| runtimes.gate());
            let program = self.executable()?;
            let lease = runtimes.and_then(|runtimes| runtimes.lease(&program));
            (program, lease)
        };
        self.prepare().map_err(|error| {
            tracing::warn!(%error, "could not prepare Antigravity's profile");
            "The Antigravity profile directory could not be created.".to_owned()
        })?;
        let mut args = vec![
            "acp".to_owned(),
            "--gemini-dir".to_owned(),
            self.profile.display().to_string(),
            "--app-data-dir".to_owned(),
            APP_DATA.to_owned(),
        ];
        let logs = self.profile.join(APP_DATA).join("log");
        if let Some(log) = log
            && std::fs::create_dir_all(&logs).is_ok()
        {
            args.push("--log-file".to_owned());
            args.push(logs.join(log).display().to_string());
        }
        let command = Command {
            program: program.display().to_string(),
            args,
            env: self.environment(extra),
            cwd: Some(cwd.to_owned()),
        };
        Ok((command, lease))
    }

    /// `agy --version`
    pub fn version_command(&self, program: &Path) -> Command {
        Command {
            program: program.display().to_string(),
            args: vec!["--version".to_owned()],
            env: self.environment(&[]),
            cwd: None,
        }
    }

    fn prepare(&self) -> std::io::Result<()> {
        let data = self.profile.join(APP_DATA);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&data)?;
        for directory in [&self.profile, &data] {
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
        }
        let mut settings = Object::new();
        settings.insert("auth".to_owned(), json!({"type": self.auth_method}));
        let mut gcp = Object::new();
        for (key, value) in [
            ("project", &self.gcp_project),
            ("location", &self.gcp_location),
        ] {
            if !value.is_empty() {
                gcp.insert(key.to_owned(), json!(value));
            }
        }
        if !gcp.is_empty() {
            settings.insert("gcp".to_owned(), Value::Object(gcp));
        }
        let settings = talia_json::stringify(&Value::Object(settings));
        std::fs::write(data.join("settings.json"), format!("{settings}\n"))?;
        let user = self.home.join(".gemini");
        let referenced = refer_to_skills(&self.profile, &user).unwrap_or_else(|error| {
            tracing::warn!(%error, "Antigravity's profile does not refer to the user's skills");
            false
        });
        for (name, is_skills) in LINKED {
            let wanted = !(is_skills && referenced);
            if let Err(error) = link(&self.profile, &user, name, wanted) {
                tracing::warn!(name, %error, "Antigravity's profile does not link the user's file");
            }
        }
        Ok(())
    }
}

/// The user's rules, MCP servers and skills, which the private profile shares.
const LINKED: [(&str, bool); 6] = [
    ("config/skills", true),
    ("antigravity-cli/skills", true),
    ("config/rules", false),
    ("AGENTS.md", false),
    ("GEMINI.md", false),
    ("config/mcp_config.json", false),
];

fn is_link(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|info| info.file_type().is_symlink())
}

/// `linkAntigravityUserConfig` for one entry. What the profile has itself stays.
fn link(profile: &Path, user: &Path, name: &str, wanted: bool) -> std::io::Result<()> {
    let (link, target) = (profile.join(name), user.join(name));
    let parent = link.parent().unwrap_or(profile);
    if parent != profile && is_link(parent) {
        return Ok(());
    }
    let present = link.read_link();
    if !wanted || !target.exists() {
        if present.is_ok_and(|present| present == target) {
            std::fs::remove_file(&link)?;
        }
        return Ok(());
    }
    if present.is_ok() {
        return Ok(());
    }
    // The agent leaves an empty file or folder where it found nothing.
    match link.symlink_metadata() {
        Ok(info) if info.is_file() && info.len() == 0 => std::fs::remove_file(&link)?,
        Ok(info) if info.is_dir() => match std::fs::remove_dir(&link) {
            Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => return Ok(()),
            removed => removed?,
        },
        Ok(_) => return Ok(()),
        Err(_) => {}
    }
    std::fs::create_dir_all(parent)?;
    symlink(target, link)
}

/// `syncAntigravityUserSkillsConfig`: names the user's skill folders in the
/// profile's `skills.json`. A linked folder would give each skill a long path,
/// which counts against the agent's budget. `false`: the file is the user's.
fn refer_to_skills(profile: &Path, user: &Path) -> std::io::Result<bool> {
    let file = profile.join("config/skills.json");
    let parent = profile.join("config");
    if is_link(&parent) {
        return Ok(false);
    }
    let folders = [
        user.join("config/skills"),
        user.join("antigravity-cli/skills"),
    ];
    let own = user.join("config/skills.json");
    let path = |path: &PathBuf| json!({"path": path.display().to_string()});
    let entries: Vec<Value> = folders
        .iter()
        .filter(|folder| folder.is_dir())
        .map(path)
        .collect();
    let mut wanted = Object::new();
    if own.is_file() {
        wanted.insert("inherits".to_owned(), json!([path(&own)]));
    }
    if !entries.is_empty() {
        wanted.insert("entries".to_owned(), json!(entries));
    }
    if is_link(&file) {
        if file.read_link()? != own {
            return Ok(false);
        }
        std::fs::remove_file(&file)?;
    }
    let present = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    let text = format!(
        "{}\n",
        talia_json::stringify(&Value::Object(wanted.clone()))
    );
    let known: Vec<Value> = folders.iter().chain([&own]).map(path).collect();
    // Only a list of the user's own places was written by this function.
    let is_ours = |text: &str| {
        let Ok(Value::Object(list)) = serde_json::from_str::<Value>(text) else {
            return false;
        };
        let places = |value: &Value| {
            value
                .as_array()
                .is_some_and(|list| list.iter().all(|place| known.contains(place)))
        };
        !list.is_empty()
            && list
                .iter()
                .all(|(key, value)| matches!(key.as_str(), "inherits" | "entries") && places(value))
    };
    if !present.is_empty() && present != text && !is_ours(&present) {
        return Ok(false);
    }
    if wanted.is_empty() {
        if !present.is_empty() {
            std::fs::remove_file(&file)?;
        }
    } else if present != text {
        std::fs::create_dir_all(&parent)?;
        let next = parent.join(".skills.json.next");
        std::fs::write(&next, text)?;
        std::fs::rename(next, file)?;
    }
    Ok(true)
}

fn certificates(env: &Env) -> Option<String> {
    let places = [
        var(env, "NIX_SSL_CERT_FILE").unwrap_or(""),
        "/etc/ssl/certs/ca-bundle.crt",
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/cert.pem",
    ];
    let found = places
        .iter()
        .find(|path| path.starts_with('/') && Path::new(path).exists());
    found.map(|path| (*path).to_owned())
}

/// Where the profile of an instance is (`resolveAntigravityInstanceDirectories`).
pub(crate) fn profile_of(state_dir: &Path, id: &str) -> PathBuf {
    let key: String = Sha256::digest(id.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    state_dir.join("providers/antigravity").join(key)
}
