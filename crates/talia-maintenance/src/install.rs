//! How the program an instance runs was installed, and so which command brings
//! it up to date (`maintenanceResolver.ts`).
//!
//! What upstream knows that is not ported (Windows' own package managers) is
//! taken for an installation talia does not update.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use talia_claude_cli::executable::find_on_path;
use talia_claude_cli::options::Env;

use crate::latest;
use crate::managers::{self, Mise};

pub const CLAUDE: &str = "claudeAgent";
pub(crate) const CODEX: &str = "codex";
const OPENCODE: &str = "opencode";
const FX: &str = "fx";
pub(crate) const ANTIGRAVITY: &str = "antigravity";
const PI: &str = "pi";
const MUSE: &str = "muse";
/// Every Homebrew installation shares one lock.
const HOMEBREW_LOCK: &str = "homebrew";
const CLAUDE_RELEASES: &str = "https://downloads.claude.ai/claude-code-releases";
/// `codex update` installs this channel's release, which can lag npm's.
const CODEX_CHANNEL: &str = "https://releases.openai.com/codex/channels/latest";
/// The release `fx upgrade` installs.
const FX_RELEASES: &str = "https://releases.fx.sh/latest.txt";
/// A script longer than this is no wrapper around another manager.
const WRAPPER_BYTES: u64 = 16 * 1024;

/// The command that updates an installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Update {
    pub executable: String,
    pub args: Vec<String>,
    /// Updates under one key run one after the other.
    pub lock_key: String,
    /// What the settings show to be copied.
    pub command: String,
    /// The command's whole environment.
    pub env: Env,
    /// Where a manager of the program is run: [`Program::folder`]. Anything
    /// else is run in the home folder.
    pub folder: Option<PathBuf>,
}

/// Whose word the newest version is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The npm registry's, through `npm` when there is one.
    Registry,
    NpmGlobal {
        npm: PathBuf,
        prefix: String,
    },
    Pnpm {
        pnpm: PathBuf,
    },
    Bun {
        bun: PathBuf,
    },
    Brew {
        brew: PathBuf,
        name: String,
        cask: bool,
    },
    /// Anthropic's release channel, for Claude's own installer.
    Releases {
        url: String,
    },
    /// `OpenAI`'s release channel, for Codex's own installer.
    CodexChannel {
        url: String,
    },
    /// fx's own list of releases.
    Fx {
        url: String,
    },
    /// The channel `agy` takes its releases from.
    Antigravity,
    /// The manifest of Muse's release channel.
    Muse {
        url: String,
    },
    /// `mise latest`, which its settings can hold behind the registry.
    Mise {
        mise: PathBuf,
        tool: &'static str,
        folder: PathBuf,
    },
    /// What the npm of Vite+'s own Node would install.
    VitePlus {
        folder: PathBuf,
    },
    /// Nobody: the newest release is not looked up.
    Unasked,
}

/// What can be done about an installation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// The server runs this.
    Run(Update),
    /// The server replaces its own download.
    Download {
        /// As `Maintenance::resolve` asks the download for them.
        installed: Option<String>,
        /// The release an install would bring.
        newest: Option<String>,
        /// The two are compared as versions, as Codex's are. Antigravity's are
        /// not: any other release than the installed one is newer.
        versions: bool,
    },
    /// Somebody else updates it: where it is, and the command to copy.
    Manual {
        path: Option<String>,
        command: Option<String>,
    },
}

/// An installation talia can say something about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    /// The package in the npm registry.
    pub package: Option<&'static str>,
    pub action: Action,
    pub source: Source,
    /// The server's and the instance's variables, for what is asked of package
    /// managers.
    pub env: Env,
}

impl Install {
    /// The order of two versions of this program (`compareVersions`).
    pub(crate) fn compare(&self, left: &str, right: &str) -> std::cmp::Ordering {
        if matches!(self.source, Source::Muse { .. }) {
            crate::muse::compare(left, right)
        } else {
            crate::semver::compare(left, right)
        }
    }
}

/// An instance's program and what it is run with.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Program {
    pub driver: String,
    /// The configured binary: a name or a path.
    pub binary: String,
    /// The environment of the instance's processes.
    pub env: Env,
    /// The server's own environment.
    pub server: Env,
    pub home: PathBuf,
    /// The installed version, when the check found one.
    pub version: Option<String>,
    /// The folder that version was read in. mise, Volta and Vite+ run another
    /// release in another folder (a project's pin or dependency), so they are
    /// asked and run here.
    pub folder: PathBuf,
    /// The program is the server's own download.
    pub downloaded: bool,
}

/// For matching, with offsets that also cut the path itself: the case of
/// ASCII only, as every other letter's length may change with it. A lock's key
/// lowers all of them, as upstream's does.
pub(crate) fn lower(path: &str) -> String {
    path.to_ascii_lowercase()
}

fn package(driver: &str, version: Option<&str>) -> Option<&'static str> {
    let major = version.and_then(|version| version.split('.').next()?.parse::<u64>().ok());
    match driver {
        CLAUDE => Some("@anthropic-ai/claude-code"),
        CODEX => Some("@openai/codex"),
        // 2.x is another package, and an update stays within its own.
        OPENCODE if major.is_some_and(|major| major >= 2) => Some("@opencode/cli"),
        OPENCODE => Some("opencode-ai"),
        PI => Some("@earendil-works/pi-coding-agent"),
        _ => None,
    }
}

/// The `npm` prefix a global package's files lie under.
fn npm_prefix(real: &str, package: &str) -> Option<String> {
    let normalized = lower(real);
    let segment = format!("/lib/node_modules/{}/", lower(package));
    let at = normalized.rfind(&segment)?;
    let before = &normalized[..at];
    if before.contains("/node_modules/") {
        return None;
    }
    // mise lays its tools out like npm globals; only its Node's are npm's.
    if let Some((_, tool)) = before.rsplit_once("/mise/installs/")
        && let Some((tool, version)) = tool.split_once('/')
        && !version.contains('/')
        && tool != "node"
    {
        return None;
    }
    Some(if at == 0 {
        "/".to_owned()
    } else {
        real[..at].to_owned()
    })
}

/// The home a standalone Codex lies in.
fn codex_home(path: &str) -> Option<&str> {
    let at = lower(path).rfind("/packages/standalone/")?;
    Some(if at == 0 { "/" } else { &path[..at] })
}

/// The home OpenCode's installer put `opencode` in.
fn opencode_home(path: &str) -> Option<&str> {
    let normalized = lower(path);
    let before = normalized.strip_suffix("/.opencode/bin/opencode")?;
    Some(if before.is_empty() {
        "/"
    } else {
        &path[..before.len()]
    })
}

/// The arguments of the program's own updater, where the path proves that it
/// installed this one.
fn native(program: &Program, path: &str) -> Option<(&'static [&'static str], Env)> {
    let normalized = lower(path);
    let server = || program.server.clone();
    match program.driver.as_str() {
        CLAUDE => (normalized.contains("/.local/share/claude/")
            || normalized.contains("/claude/versions/"))
        .then(|| (&["update"][..], server())),
        CODEX => codex_home(path).map(|home| {
            let mut env = server();
            env.insert("CODEX_HOME".into(), home.into());
            (&["update"][..], env)
        }),
        OPENCODE => opencode_home(path).map(|home| {
            let mut env = server();
            env.insert("HOME".into(), home.into());
            (&["upgrade", "--method", "curl"][..], env)
        }),
        _ => None,
    }
}

/// A word of the command as a shell takes it.
fn quoted(word: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_./:@=-".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

fn update(executable: &str, args: &[&str], lock_key: &str, env: Env) -> Update {
    let words = std::iter::once(executable).chain(args.iter().copied());
    Update {
        executable: executable.to_owned(),
        args: args.iter().map(|&arg| arg.to_owned()).collect(),
        lock_key: lock_key.to_owned(),
        command: words.map(quoted).collect::<Vec<_>>().join(" "),
        env,
        folder: None,
    }
}

/// A keg's kind, name and prefix.
fn keg(real: &str) -> Option<(bool, &str, &str)> {
    let normalized = lower(real);
    for (segment, cask) in [("/cellar/", false), ("/caskroom/", true)] {
        let Some(at) = normalized.rfind(segment) else {
            continue;
        };
        let mut rest = real[at + segment.len()..].split('/');
        let (name, version, file) = (rest.next(), rest.next(), rest.next());
        if let (Some(name), Some(_), Some(_)) = (name, version, file) {
            return Some((cask, name, &real[..at]));
        }
    }
    None
}

/// The program as an absolute name. It is looked for from the server's folder
/// and run from the home folder, where a relative name means another file.
pub(crate) fn which(name: &str, env: &Env) -> Option<PathBuf> {
    find_on_path(name, env).and_then(|path| std::path::absolute(path).ok())
}

/// Asks a package manager one thing.
pub(crate) type Probe<'a> = &'a (
        dyn Fn(
    PathBuf,
    Vec<String>,
    Env,
) -> futures_util::future::BoxFuture<'static, Option<String>>
            + Send
            + Sync
    );

/// The `brew` that owns the keg: the one on `PATH` first, as wrappers make the
/// keg's own refuse.
async fn brew_of(prefix: &str, env: &Env, probe: Probe<'_>) -> Option<PathBuf> {
    let own = Path::new(prefix).join("bin/brew");
    let candidates = [which("brew", env), own.is_file().then_some(own)];
    for brew in candidates.into_iter().flatten() {
        let Some(said) = probe(brew.clone(), vec!["--prefix".to_owned()], env.clone()).await else {
            continue;
        };
        let said = said.trim();
        if said.is_empty() {
            continue;
        }
        let real = std::fs::canonicalize(said).unwrap_or_else(|_| PathBuf::from(said));
        if lower(&real.to_string_lossy()) == lower(prefix) {
            return Some(brew);
        }
    }
    None
}

/// Whether a lowercased path lies where the variables say mise keeps its tools
/// (`isMiseCommandPath`). npm globals under mise's own Node are npm's.
pub(crate) fn under_mise(path: &str, env: &Env) -> bool {
    let folder = |variable: &str, below: &str| {
        let root = env.get(OsStr::new(variable))?.to_str()?;
        (!root.is_empty()).then(|| format!("{}{below}/", lower(root).trim_end_matches('/')))
    };
    let installs = [
        folder("MISE_DATA_DIR", "/installs"),
        folder("MISE_DATA_DIR", "/i"),
        folder("MISE_SYSTEM_DATA_DIR", "/installs"),
        folder("MISE_INSTALLS_DIR", ""),
        folder("MISE_INSTALL_STORE_DIR", ""),
        folder("MISE_SYSTEM_INSTALLS_DIR", ""),
    ];
    let others = [
        folder("MISE_DATA_DIR", "/shims"),
        folder("MISE_DATA_DIR", "/command-wrappers"),
        folder("MISE_SYSTEM_DATA_DIR", "/shims"),
    ];
    let under = |root: &String| path.starts_with(root.as_str());
    let tool = |root: &String| under(root) && !path.starts_with(&format!("{root}node/"));
    installs.iter().flatten().any(tool) || others.iter().flatten().any(under)
}

impl Install {
    /// The command the server runs to update it, where it runs one.
    #[must_use]
    pub fn update(&self) -> Option<&Update> {
        match &self.action {
            Action::Run(update) => Some(update),
            Action::Download { .. } | Action::Manual { .. } => None,
        }
    }
}

/// The program on `PATH` and where its links lead.
fn located(program: &Program) -> Option<(String, String)> {
    let binary = if program.binary.trim().is_empty() {
        match program.driver.as_str() {
            CLAUDE => "claude",
            other => other,
        }
    } else {
        program.binary.trim()
    };
    let resolved = which(binary, &program.env)?;
    let real = std::fs::canonicalize(&resolved).ok()?;
    Some((resolved.to_str()?.to_owned(), real.to_str()?.to_owned()))
}

/// What a file short enough to be a wrapper says (`readWrapperScript`).
pub(crate) fn wrapper_script(path: &str) -> String {
    let short = std::fs::metadata(path).is_ok_and(|file| file.len() <= WRAPPER_BYTES);
    let text = short.then(|| std::fs::read_to_string(path).ok()).flatten();
    text.unwrap_or_default()
}

/// Whether the file is a script that runs mise (`isMiseWrapperScript`).
pub(crate) fn mise_wrapper(path: &str) -> bool {
    let text = wrapper_script(path);
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.starts_with("#!")
        && text.match_indices("mise").any(|(at, _)| {
            let after = &text[at + "mise".len()..];
            let rest = after.trim_start();
            let command = ["x", "exec"].iter().any(|command| {
                rest.strip_prefix(command)
                    .is_some_and(|rest| !rest.starts_with(word))
            });
            !text[..at].ends_with(word) && rest.len() < after.len() && command
        })
}

/// The port that installed the program (`resolveMacPortsOwner`): `Some(None)`
/// when MacPorts owns it and no usable name can be had.
async fn macports(paths: [&str; 2], env: &Env, probe: Probe<'_>) -> Option<Option<String>> {
    let folders = paths
        .iter()
        .flat_map(|path| Path::new(path).ancestors().skip(1));
    let mut seen = Vec::new();
    for folder in folders {
        let port = folder.join("bin/port");
        if seen.contains(&port) || !port.exists() {
            continue;
        }
        seen.push(port.clone());
        let prefix = format!("{}/", lower(folder.to_str()?).trim_end_matches('/'));
        let mut args = vec!["provides".to_owned()];
        args.extend(
            paths
                .iter()
                .filter(|path| lower(path).starts_with(&prefix))
                .map(|&path| path.to_owned()),
        );
        args.dedup();
        if args.len() == 1 {
            continue;
        }
        let Some(said) = probe(port, args, env.clone()).await else {
            return Some(None);
        };
        if let Some((_, after)) = said.split_once("is provided by: ") {
            let name = after.split_whitespace().next().unwrap_or_default();
            let usable = |c: char| c.is_ascii_alphanumeric() || "_.+-".contains(c);
            return Some((!name.is_empty() && name.chars().all(usable)).then(|| name.to_owned()));
        }
    }
    None
}

/// `fx upgrade` came after 0.0.13 to need Darwin 24, and does not look itself.
async fn too_old_for_fx(env: &Env, probe: Probe<'_>) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    let said = match which("uname", env) {
        Some(uname) => probe(uname, vec!["-r".to_owned()], env.clone()).await,
        None => None,
    };
    let major = said.and_then(|said| said.split('.').next()?.trim().parse::<u64>().ok());
    major.is_none_or(|major| major < 24)
}

/// `makeFxMaintenance`
async fn fx(program: &Program, probe: Probe<'_>) -> Option<Install> {
    let env = &program.env;
    let (resolved, real) = located(program)?;
    if too_old_for_fx(env, probe).await {
        return None;
    }
    let install = |action, source| {
        Some(Install {
            package: None,
            action,
            source,
            env: env.clone(),
        })
    };
    let manual = |command: Option<String>| Action::Manual {
        path: Some(real.clone()),
        command,
    };
    let channel = || Source::Fx {
        url: FX_RELEASES.to_owned(),
    };
    // fx is in no mise registry, so what mise owns is left to it.
    let paths = [resolved.as_str(), real.as_str()];
    let mise = lower(&real).ends_with("/mise")
        || paths.iter().any(|path| {
            let path = lower(path);
            path.contains("/mise/") && !path.contains("/mise/installs/node/")
                || under_mise(&path, env)
        })
        || mise_wrapper(&real);
    if mise {
        return install(manual(None), channel());
    }
    if paths
        .iter()
        .any(|path| lower(path).starts_with("/nix/store/"))
    {
        return install(manual(None), Source::Unasked);
    }
    if let Some(port) = macports(paths, env, probe).await {
        let command = port.map(|name| format!("sudo port upgrade {name}"));
        return install(manual(command), Source::Unasked);
    }
    if let Some((cask, name, keg_prefix)) = keg(&real) {
        if cask || name != "fx-agent" {
            return None;
        }
        let brew = brew_of(keg_prefix, env, probe).await?;
        return homebrew(None, brew, name, false, env);
    }
    let update = update(&resolved, &["upgrade"], &format!("fx:{real}"), env.clone());
    install(Action::Run(update), channel())
}

/// Whether what runs is a shim or a script that leads elsewhere
/// (`isLauncherExecutable`).
fn launcher(path: &str) -> bool {
    let name = lower(path.rsplit('/').next().unwrap_or_default());
    let mut start = [0; 2];
    let script = std::fs::File::open(path)
        .and_then(|mut file| std::io::Read::read_exact(&mut file, &mut start))
        .is_ok_and(|()| start == *b"#!");
    matches!(&*name, "volta-shim" | "mise" | "aqua-proxy") || script
}

/// The server's own download, whose releases `Maintenance::resolve` asks for.
fn download(program: &Program, versions: bool) -> Install {
    let action = Action::Download {
        installed: None,
        newest: None,
        versions,
    };
    Install {
        package: None,
        action,
        source: Source::Unasked,
        env: program.env.clone(),
    }
}

/// Whether `installed` is behind the release an install would bring.
pub(crate) fn behind(installed: &str, newest: &str, versions: bool) -> bool {
    if versions {
        crate::semver::compare(installed, newest).is_lt()
    } else {
        installed != newest
    }
}

/// `antigravityManagedMaintenanceCapabilities` and
/// `resolveAntigravityPathMaintenance`: the server's download is replaced by
/// the server, an `agy` that Google's installer put there updates itself, and
/// any other is left to whoever installed it.
fn antigravity(program: &Program) -> Option<Install> {
    let install = |action, source| {
        Some(Install {
            package: None,
            action,
            source,
            env: program.env.clone(),
        })
    };
    if program.downloaded {
        return Some(download(program, false));
    }
    let manual = |path: &str| Action::Manual {
        path: Some(path.to_owned()),
        command: None,
    };
    let path = program.binary.as_str();
    let Some(real) = std::fs::canonicalize(path).ok() else {
        return install(manual(path), Source::Antigravity);
    };
    let real = real.to_str()?;
    let home = program.env.get(OsStr::new("HOME"));
    let home = home.filter(|home| !home.is_empty());
    let home = home.map_or_else(|| program.home.clone(), PathBuf::from);
    let real_home = std::fs::canonicalize(&home).unwrap_or_else(|_| home.clone());
    let standalone = [home, real_home]
        .iter()
        .any(|home| home.join(".local/bin/agy") == Path::new(real));
    let writable = |path: &Path| rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok();
    let owned = [path, real]
        .iter()
        .any(|path| lower(path).starts_with("/nix/store/"))
        || keg(real).is_some()
        || launcher(real);
    if owned
        || !standalone
        || !writable(Path::new(real))
        || !Path::new(real).parent().is_some_and(writable)
    {
        return install(manual(real), Source::Antigravity);
    }
    let mut env = program.env.clone();
    env.retain(|name, _| !name.eq_ignore_ascii_case("AGY_CLI_DISABLE_AUTO_UPDATE"));
    let lock = format!("antigravity-path:{}", real.to_lowercase());
    let mut update = update(real, &["update"], &lock, env);
    update.command = "agy update".to_owned();
    install(Action::Run(update), Source::Antigravity)
}

/// Whether the program is Pi's own binary release, which has `export-html`
/// beside it, or a distribution's script that execs it (`isBunBinaryRelease`).
fn pi_binary_release(path: &str) -> bool {
    let beside = |binary: &str| {
        std::fs::canonicalize(binary).is_ok_and(|real| {
            let folder = real.parent();
            folder.is_some_and(|folder| folder.join("export-html").exists())
        })
    };
    if beside(path) {
        return true;
    }
    let script = wrapper_script(path);
    let blank = [' ', '\t'];
    let target = script.lines().find_map(|line| {
        let rest = line.trim_start_matches(blank).strip_prefix("exec")?;
        let after = rest.trim_start_matches(blank);
        if after.len() == rest.len() {
            return None;
        }
        let word = match after.chars().next()? {
            quote @ ('"' | '\'') => after[1..].split_once(quote)?.0,
            _ => after.split_whitespace().next()?,
        };
        (word.starts_with('/') && word.len() > 1).then_some(word)
    });
    script.starts_with("#!") && target.is_some_and(beside)
}

/// Whether Pi was told how to update itself, which it then does for any install.
fn pi_updater_configured(program: &Program) -> bool {
    let var = |name: &str| {
        let value = program.env.get(OsStr::new(name))?.to_str()?;
        (!value.is_empty()).then_some(value)
    };
    if var("PI_SELF_UPDATE_COMMAND").is_some_and(|command| !command.trim().is_empty()) {
        return true;
    }
    let home = var("HOME").map_or_else(|| program.home.clone(), PathBuf::from);
    let agent = match var("PI_CODING_AGENT_DIR") {
        Some("~") => home,
        Some(folder) => match folder.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(folder),
        },
        None => home.join(".pi/agent"),
    };
    let text = std::fs::read_to_string(agent.join("settings.json")).unwrap_or_default();
    let settings = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
    settings["selfUpdateCommand"]
        .as_array()
        .is_some_and(|words| !words.is_empty() && words.iter().all(serde_json::Value::is_string))
}

/// Where upstream's chain ends for Pi: its own updater, unless a package holds
/// it or it is the binary release, which `pi update --self` always refuses.
fn pi_fallback(program: &Program, resolved: &str, real: &str) -> Action {
    let packaged = [resolved, real]
        .iter()
        .any(|path| lower(path).contains("/node_modules/"));
    if packaged || pi_binary_release(resolved) && !pi_updater_configured(program) {
        Action::Manual {
            path: Some(real.to_owned()),
            command: None,
        }
    } else {
        let args = ["update", "--self"];
        Action::Run(update(resolved, &args, "pi-native", program.server.clone()))
    }
}

/// `brew upgrade` of the keg that holds the program.
fn homebrew(
    package: Option<&'static str>,
    brew: PathBuf,
    name: &str,
    cask: bool,
    env: &Env,
) -> Option<Install> {
    let args: &[&str] = if cask {
        &["upgrade", "--cask", name]
    } else {
        &["upgrade", name]
    };
    let mut update = update(brew.to_str()?, args, HOMEBREW_LOCK, env.clone());
    update.command = format!("brew {}", args.join(" "));
    Some(Install {
        package,
        action: Action::Run(update),
        source: Source::Brew {
            brew,
            name: name.to_owned(),
            cask,
        },
        env: env.clone(),
    })
}

/// `museMaintenance`: Muse's launcher brings its own installation up to date,
/// and a binary on its own is left to whoever installed it.
fn muse(program: &Program) -> Option<Install> {
    let (resolved, real) = located(program)?;
    let managed = mise_wrapper(&real)
        || [&resolved, &real].iter().any(|path| {
            let path = lower(path);
            path.contains("/mise/") || under_mise(&path, &program.env) || path.ends_with("/mise")
        });
    // mise would know the newest release it installs; talia does not ask it.
    if managed {
        return None;
    }
    let source = match crate::muse::manifest(&program.env) {
        Some(url) => Source::Muse { url },
        None => Source::Unasked,
    };
    let action = if crate::muse::is_launcher(&real) {
        let variables = crate::muse::update_variables(&program.env);
        let mut env = program.env.clone();
        let mut command = String::new();
        for (name, value) in &variables {
            env.insert((*name).into(), value.into());
            command.push_str(&format!("{name}={} ", crate::muse::quoted(value)));
        }
        command.push_str(&crate::muse::quoted(&resolved));
        command.push_str(" --version");
        let mut update = update(&resolved, &["--version"], &format!("muse:{real}"), env);
        update.command = command;
        Action::Run(update)
    } else {
        Action::Manual {
            path: None,
            command: None,
        }
    };
    Some(Install {
        package: None,
        action,
        source,
        env: program.env.clone(),
    })
}

/// The installation of `program`, when talia can say something about it.
pub(crate) async fn resolve(program: &Program, probe: Probe<'_>) -> Option<Install> {
    match program.driver.as_str() {
        FX => return fx(program, probe).await,
        ANTIGRAVITY => return antigravity(program),
        MUSE => return muse(program),
        // The one the server installed; one of the person's own comes the
        // usual way.
        CODEX if program.downloaded => return Some(download(program, true)),
        _ => {}
    }
    let package = package(&program.driver, program.version.as_deref())?;
    let env = &program.env;
    let (resolved, real) = located(program)?;
    let (resolved, real) = managers::followed(resolved, real, env);
    let paths = [lower(&resolved), lower(&real)];
    let any = |test: &dyn Fn(&str) -> bool| paths.iter().any(|path| test(path));
    let pi = program.driver == PI;
    // Where upstream only says who updates it.
    let left = |path: &str, command: Option<String>| {
        Some(Install {
            package: Some(package),
            action: Action::Manual {
                path: Some(path.to_owned()),
                command,
            },
            source: Source::Registry,
            env: env.clone(),
        })
    };
    let manual = |command: Option<String>| left(&real, command);
    let tool = match program.driver.as_str() {
        CLAUDE => "claude",
        CODEX => "codex",
        OPENCODE => "opencode",
        _ => "pi",
    };
    let asked = managers::Asked {
        tool,
        // mise's `opencode` follows releases into 2.x, which would take a 1.x
        // across that line.
        upgrades: package != "opencode-ai",
        version: program.version.as_deref(),
        resolved: &resolved,
        real: &real,
        env,
    };
    // Volta's Pi would take `pi update --self` for its own, which writes with
    // npm into Volta's folder. A link to the shim proves nothing.
    let voltas = any(&|path| {
        path.contains("/.volta/")
            || path.ends_with("/volta-shim")
            || path.ends_with("/volta-shim.exe")
    });
    if pi && voltas && !managers::of_volta(&resolved, &real, package) {
        return None;
    }
    let there = latest::in_folder(program.folder.clone());
    match managers::mise(asked, &there).await {
        Some(Mise::Manual(path)) => return left(&path, None),
        Some(Mise::Upgrade { mise, configured }) => {
            let args = ["upgrade", &configured];
            let mut update = update(mise.to_str()?, &args, "mise", env.clone());
            update.command = format!("mise {}", args.join(" "));
            let folder = program.folder.clone();
            update.folder = Some(folder.clone());
            return Some(Install {
                package: Some(package),
                action: Action::Run(update),
                source: Source::Mise { mise, tool, folder },
                env: env.clone(),
            });
        }
        None => {}
    }
    // Read-only, or MacPorts'.
    if any(&|path| path.starts_with("/nix/store/")) {
        return if pi { manual(None) } else { None };
    }
    if pi && let Some(port) = macports([&resolved, &real], env, probe).await {
        return manual(port.map(|name| format!("sudo port upgrade {name}")));
    }
    if any(&|path| path.starts_with("/opt/local/")) {
        return None;
    }
    let found = |update: Update, source: Source| {
        Some(Install {
            package: Some(package),
            action: Action::Run(update),
            source,
            env: env.clone(),
        })
    };
    let prefix = npm_prefix(&real, package);
    // The program's own updater, where its path proves it: a launcher can
    // still hand on to an install that is npm's.
    let own = native(program, &resolved).or_else(|| native(program, &real));
    if let Some((args, env)) = own
        && prefix.is_none()
    {
        let lock = format!("{}-native", program.driver);
        let source = if program.driver == CLAUDE {
            let managed = managed_folder(cfg!(target_os = "macos"));
            let channel = claude_channel(&program.server, &program.home, managed);
            Source::Releases {
                url: format!("{CLAUDE_RELEASES}/{channel}"),
            }
        } else if program.driver == CODEX {
            Source::CodexChannel {
                url: CODEX_CHANNEL.to_owned(),
            }
        } else {
            Source::Registry
        };
        return found(update(&resolved, args, &lock, env), source);
    }
    let latest = format!("{package}@latest");
    if any(&managers::in_vite_plus) {
        let args = ["i", "-g", package];
        let mut update = update("vp", &args, "vite-plus-global", env.clone());
        let folder = program.folder.clone();
        update.folder = Some(folder.clone());
        return found(update, Source::VitePlus { folder });
    }
    let bun = [&resolved, &real].into_iter().find(|path| {
        lower(path)
            .rsplit_once("/.bun/bin/")
            .is_some_and(|(_, name)| !name.is_empty() && !name.contains('/'))
    });
    if let Some(path) = bun {
        // A service with XDG_CACHE_HOME would update another global install.
        let mut env = env.clone();
        let root = Path::new(path).parent()?.parent()?;
        env.insert("BUN_INSTALL".into(), root.into());
        let source = Source::Bun {
            bun: which("bun", &env)?,
        };
        let update = update("bun", &["i", "-g", &latest], "bun-global", env.clone());
        return Some(Install {
            package: Some(package),
            action: Action::Run(update),
            source,
            env,
        });
    }
    if any(&|path| {
        [
            "/.local/share/pnpm/",
            "/library/pnpm/",
            "/local/share/pnpm/",
            "/pnpm/global/",
        ]
        .iter()
        .any(|part| path.contains(part))
    }) {
        let pnpm = which("pnpm", env)?;
        let version = probe(pnpm.clone(), vec!["--version".to_owned()], env.clone()).await;
        // pnpm 10 skips scripts it was not told to run, which 10.4 learned.
        let allow = format!("--allow-build={package}");
        let mut args = vec!["add", "-g"];
        if version.is_some_and(|version| crate::semver::compare(version.trim(), "10.4.0").is_ge()) {
            args.push(&allow);
        }
        args.push(&latest);
        return found(
            update("pnpm", &args, "pnpm-global", env.clone()),
            Source::Pnpm { pnpm },
        );
    }
    if any(&|path| {
        path.contains("/yarn/global/node_modules/")
            || path.contains("/yarn/data/global/node_modules/")
    }) {
        let args = ["global", "add", &latest];
        return found(
            update("yarn", &args, "yarn-global", env.clone()),
            Source::Registry,
        );
    }
    if managers::of_volta(&resolved, &real, package) {
        // In a project that depends on the package, Volta's shim runs that
        // one, and `volta install` would update another.
        let held = managers::volta_version(&resolved, package);
        if program.version.is_none() || held != program.version {
            return left(&real, None);
        }
        let args = ["install", &latest];
        let mut update = update("volta", &args, "volta", env.clone());
        update.folder = Some(program.folder.clone());
        return found(update, Source::Registry);
    }
    // npm's proof outranks a Homebrew keg around it.
    if let Some(prefix) = prefix {
        let allow = format!("--allow-scripts={package}");
        let args = ["install", "-g", "--prefix", &prefix, &allow, &latest];
        let lock = format!("npm-global:{}", prefix.to_lowercase());
        let source = match which("npm", env) {
            Some(npm) => Source::NpmGlobal {
                npm,
                prefix: prefix.clone(),
            },
            None => Source::Registry,
        };
        return found(update("npm", &args, &lock, env.clone()), source);
    }
    if let Some((cask, name, keg_prefix)) = keg(&real)
        && let Some(brew) = brew_of(keg_prefix, env, probe).await
    {
        return homebrew(Some(package), brew, name, cask, env);
    }
    pi.then(|| Install {
        package: Some(package),
        action: pi_fallback(program, &resolved, &real),
        source: Source::Registry,
        env: env.clone(),
    })
}

/// Where an administrator's settings of Claude lie (`readUpdateChannel`).
fn managed_folder(macos: bool) -> &'static Path {
    Path::new(if macos {
        "/Library/Application Support/ClaudeCode"
    } else {
        "/etc/claude-code"
    })
}

/// The release channel Claude's settings ask `claude update` for. It reads the
/// server's configuration folder, not the instance's.
fn claude_channel(server: &Env, home: &Path, managed: &Path) -> String {
    let config = server
        .get(OsStr::new("CLAUDE_CONFIG_DIR"))
        .filter(|folder| !folder.is_empty())
        .map_or_else(|| home.join(".claude"), PathBuf::from);
    let mut files = vec![
        config.join("settings.json"),
        managed.join("managed-settings.json"),
    ];
    let mut drop_ins: Vec<PathBuf> = std::fs::read_dir(managed.join("managed-settings.d"))
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
            name.ends_with(".json") && !name.starts_with('.')
        })
        .collect();
    drop_ins.sort();
    files.extend(drop_ins);
    files
        .iter()
        .filter_map(|file| std::fs::read_to_string(file).ok())
        .filter_map(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .filter_map(|settings| match settings["autoUpdatesChannel"].as_str()? {
            channel @ ("latest" | "stable") => Some(channel.to_owned()),
            _ => None,
        })
        .next_back()
        .unwrap_or_else(|| "latest".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `claude update` installs what the managed settings' channel names. With
    /// another one compared, a finished update looks as if it did nothing.
    #[test]
    fn the_channel_is_the_managed_settings_one() -> std::io::Result<()> {
        let folder = tempfile::tempdir()?;
        let (home, managed) = (folder.path().join("home"), folder.path().join("managed"));
        std::fs::create_dir_all(home.join(".claude"))?;
        std::fs::create_dir_all(managed.join("managed-settings.d"))?;
        let channel = || claude_channel(&Env::new(), &home, &managed);
        assert_eq!(channel(), "latest");
        let stable = r#"{"autoUpdatesChannel":"stable"}"#;
        std::fs::write(managed.join("managed-settings.json"), stable)?;
        assert_eq!(channel(), "stable");
        let latest = r#"{"autoUpdatesChannel":"latest"}"#;
        std::fs::write(managed.join("managed-settings.d/10-channel.json"), latest)?;
        assert_eq!(channel(), "latest");
        Ok(())
    }

    #[test]
    fn the_managed_settings_of_a_mac_lie_in_its_library() {
        let mac = "/Library/Application Support/ClaudeCode";
        assert_eq!(managed_folder(true), Path::new(mac));
        assert_eq!(managed_folder(false), Path::new("/etc/claude-code"));
    }
}
