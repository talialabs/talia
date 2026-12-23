//! What mise, Volta and Vite+ installed (`maintenanceResolver.ts`). A button
//! runs a program on the person's machine, so each manager has to say or show
//! that the program that runs is its own.

use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_claude_cli::options::Env;

use crate::install::{Probe, lower, mise_wrapper, under_mise, which, wrapper_script};

/// The command to run and where its links lead, past the shims that hand on to
/// the next program of the same name on `PATH`: Omarchy's per-account
/// dispatcher, and Vite+'s shim after `vp env off`.
pub(crate) fn followed(resolved: String, real: String, env: &Env) -> (String, String) {
    let mut found = (resolved, real);
    if lower(&found.0).contains("/omarchy/agent-accounts/bin/") {
        found = next_on_path(found, env);
    }
    if in_vite_plus(&found.0) && vite_plus_hands_on(&found.0, env) {
        found = next_on_path(found, env);
    }
    found
}

/// The command once the folder of `found` is off `PATH`.
fn next_on_path(found: (String, String), env: &Env) -> (String, String) {
    let shim = Path::new(&found.0);
    let folder_key = |folder: &Path| Some(lower(folder.to_str()?).trim_end_matches('/').to_owned());
    let shims = shim.parent().and_then(folder_key);
    let mut without = env.clone();
    if let Some(path) = env.get(std::ffi::OsStr::new("PATH")) {
        let others = std::env::split_paths(path).filter(|folder| folder_key(folder) != shims);
        if let Ok(others) = std::env::join_paths(others) {
            without.insert("PATH".into(), others);
        }
    }
    let name = shim.file_name().and_then(|name| name.to_str());
    let next = name.and_then(|name| which(program_name(name), &without));
    let Some(next) = next else {
        return found;
    };
    let real = std::fs::canonicalize(&next).unwrap_or_else(|_| next.clone());
    match (next.to_str(), real.to_str()) {
        (Some(next), Some(real)) => (next.to_owned(), real.to_owned()),
        _ => found,
    }
}

/// A file's name without what Windows adds to a program's.
fn program_name(name: &str) -> &str {
    let lowered = lower(name);
    [".exe", ".cmd", ".bat", ".ps1"]
        .iter()
        .find(|end| lowered.ends_with(*end))
        .map_or(name, |end| &name[..name.len() - end.len()])
}

/// Whether the path is a shim of Vite+: in `~/.vite-plus`, the XDG layout or
/// that of Windows.
pub(crate) fn in_vite_plus(path: &str) -> bool {
    let path = lower(path);
    [
        "/.vite-plus/",
        "/.local/share/vite-plus/",
        "/appdata/local/vite-plus/",
    ]
    .iter()
    .any(|root| path.contains(&format!("{root}bin/")))
}

/// Whether Vite+ is set to use the next program on `PATH` (`shimMode`).
fn vite_plus_hands_on(shim: &str, env: &Env) -> bool {
    let variable = |name: &str| {
        let value = env.get(std::ffi::OsStr::new(name))?.to_str()?;
        (!value.is_empty()).then_some(value)
    };
    let Some(data) = Path::new(shim).parent().and_then(Path::parent) else {
        return false;
    };
    let mut folders = Vec::new();
    // The XDG layout keeps the shims and the configuration apart.
    if variable("VP_HOME").is_none()
        && let Some(home) = data
            .to_str()
            .and_then(|data| data.strip_suffix("/.local/share/vite-plus"))
    {
        let config = variable("XDG_CONFIG_HOME")
            .map_or_else(|| Path::new(home).join(".config"), PathBuf::from);
        folders.push(config.join("vite-plus"));
    }
    folders.push(data.to_owned());
    let text = folders
        .iter()
        .find_map(|folder| std::fs::read_to_string(folder.join("config.json")).ok());
    let config = text.and_then(|text| serde_json::from_str::<Value>(&text).ok());
    config.is_some_and(|config| config["shimMode"] == "system_first")
}

/// Whether the program is a package that Volta installed: Volta holds the
/// package in the home the command is in, and the command is Volta's.
pub(crate) fn of_volta(resolved: &str, real: &str, package: &str) -> bool {
    let Some(home) = Path::new(resolved).parent().and_then(Path::parent) else {
        return false;
    };
    let mut held = home.join("tools/image/packages");
    held.extend(package.split('/'));
    if !held.exists() {
        return false;
    }
    let real_path = lower(real);
    let name = real_path.rsplit('/').next();
    if matches!(name, Some("volta-shim" | "volta-shim.exe")) {
        return true;
    }
    let script = wrapper_script(real).replace("\r\n", "\n");
    let script = script.strip_suffix('\n').unwrap_or(&script);
    script == "@echo off\nvolta run %~n0 %*"
        || script == "#!/bin/bash\nvolta run \"$(basename $0)\" \"$@\""
}

/// The release of the package in Volta's home, which the command is in.
pub(crate) fn volta_version(resolved: &str, package: &str) -> Option<String> {
    let home = Path::new(resolved).parent()?.parent()?;
    let held = home.join("tools/image/packages").join(package);
    // Where npm puts it on Unix, and on Windows.
    let text = ["lib/node_modules", "node_modules"].iter().find_map(|at| {
        std::fs::read_to_string(held.join(at).join(package).join("package.json")).ok()
    })?;
    let manifest: Value = serde_json::from_str(&text).ok()?;
    Some(manifest["version"].as_str()?.to_owned())
}

/// What mise has to do with a program.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Mise {
    /// It is mise's, and no upgrade of mise would change what runs.
    Manual(String),
    /// `mise upgrade <tool>` brings the program that runs up to date.
    Upgrade {
        mise: PathBuf,
        /// As the person's configuration names it.
        configured: String,
    },
}

/// One install of `mise ls --json --installed`.
#[derive(serde::Deserialize)]
struct Installed {
    install_path: String,
    requested_version: Option<String>,
    version: Option<String>,
    active: Option<bool>,
}

/// The installs a listing of one tool holds; none of another tool's.
fn tool_installs(listing: &str, tool: &str) -> Vec<Installed> {
    if let Ok(installs) = serde_json::from_str::<Vec<Installed>>(listing) {
        return installs;
    }
    let mut by_tool = by_tool(listing).unwrap_or_default();
    if by_tool.iter().any(|(name, _)| name != tool) {
        return Vec::new();
    }
    by_tool
        .pop()
        .map(|(_, installs)| installs)
        .unwrap_or_default()
}

/// A listing of all tools, in mise's order.
fn by_tool(listing: &str) -> Option<Vec<(String, Vec<Installed>)>> {
    let tools: serde_json::Map<String, Value> = serde_json::from_str(listing).ok()?;
    tools
        .into_iter()
        .map(|(tool, installs)| Some((tool, serde_json::from_value(installs).ok()?)))
        .collect()
}

/// A lowercased path lies under `folder`.
fn is_under(path: &str, folder: &str) -> bool {
    path.starts_with(&format!("{}/", lower(folder).trim_end_matches('/')))
}

fn real_path(path: &str) -> String {
    let real = std::fs::canonicalize(path).ok();
    real.and_then(|real| real.to_str().map(str::to_owned))
        .unwrap_or_else(|| path.to_owned())
}

/// Whether the path is one of mise's (`isMiseCommandPath`). npm globals under
/// mise's own Node are npm's.
fn mise_path(path: &str, env: &Env) -> bool {
    let path = lower(path);
    path.contains("/mise/installs/") && !path.contains("/mise/installs/node/")
        || path.contains("/mise/shims/")
        || path.contains("/mise/command-wrappers/")
        || under_mise(&path, env)
}

/// What is asked about: the program, and the mise tool its driver is in mise's
/// registry.
pub(crate) struct Asked<'a> {
    pub tool: &'a str,
    /// Without it mise's installs are claimed and left alone.
    pub upgrades: bool,
    /// The release that was read of the program.
    pub version: Option<&'a str>,
    pub resolved: &'a str,
    pub real: &'a str,
    pub env: &'a Env,
}

/// `resolveMiseProviderMaintenance`; `None` when the program is not mise's.
pub(crate) async fn mise(asked: Asked<'_>, probe: Probe<'_>) -> Option<Mise> {
    let Asked {
        tool,
        upgrades,
        version,
        resolved,
        real,
        env,
    } = asked;
    // A shim or command wrapper is a link to mise itself.
    let real_name = lower(real);
    let shim = matches!(real_name.rsplit('/').next(), Some("mise" | "mise.exe"));
    let looks =
        shim || [resolved, real].iter().any(|path| mise_path(path, env)) || mise_wrapper(real);
    let not_owned = |path: &str| looks.then(|| Mise::Manual(path.to_owned()));
    let manual = |path: &str| Some(Mise::Manual(path.to_owned()));
    // A shim runs what mise resolves for its own name.
    let command = lower(resolved);
    let command = command.rsplit('/').next().map(program_name);
    if shim && command != Some(tool) {
        return manual(real);
    }
    let Some(mise) = which("mise", env).or_else(|| shim.then(|| PathBuf::from(real))) else {
        return not_owned(real);
    };
    let ask = |args: &[&str]| {
        let args = args.iter().map(|&arg| arg.to_owned()).collect();
        probe(mise.clone(), args, env.clone())
    };
    // Asked off mise's usual paths too: `MISE_DATA_DIR` can put installs
    // anywhere.
    let said = ask(&["which", tool]).await.unwrap_or_default();
    let resolves = Some(said.trim())
        .filter(|path| !path.is_empty())
        .map(real_path);
    // A shim runs whatever mise resolves; otherwise the configured program.
    let binary = if shim {
        resolves.clone()
    } else {
        Some(real.to_owned())
    };
    let Some(binary) = binary else {
        return manual(real);
    };
    let lowered = lower(&binary);
    let runs = resolves.is_some_and(|path| lower(&path) == lowered);
    let listing = ask(&["ls", "--json", "--installed", tool]).await;
    let Some(listing) = listing.filter(|listing| !listing.is_empty()) else {
        return if runs {
            manual(&binary)
        } else {
            not_owned(&binary)
        };
    };
    // An inactive or shadowed install is still mise's.
    let owning: Vec<Installed> = tool_installs(&listing, tool)
        .into_iter()
        .filter(|install| is_under(&lowered, &real_path(&install.install_path)))
        .collect();
    // `mise which` also resolves programs of other tools, such as npm globals
    // under mise's Node.
    if owning.is_empty() {
        return not_owned(&binary);
    }
    let latest = owning.into_iter().find(|install| {
        install.active == Some(true) && install.requested_version.as_deref() == Some("latest")
    });
    let Some(install) = latest.filter(|_| runs && upgrades) else {
        return manual(&binary);
    };
    // What was read may be another release than the one mise would upgrade.
    if version.is_none() || install.version.as_deref() != version {
        return manual(&binary);
    }
    // A launcher of one version's folder would keep running what the upgrade
    // prunes: only the `latest` link, which the upgrade moves, will do.
    if !shim {
        let folder = install.install_path.trim_end_matches('/');
        let folder = folder.rsplit_once('/').map_or(folder, |(folder, _)| folder);
        let resolved = lower(resolved);
        let linked = [folder.to_owned(), real_path(folder)];
        if !linked
            .iter()
            .any(|folder| is_under(&resolved, &format!("{folder}/latest")))
        {
            return manual(&binary);
        }
    }
    // `mise upgrade <short name>` skips a tool configured by its backend's name,
    // like `npm:<package>`.
    let all = ask(&["ls", "--json", "--installed"]).await;
    let configured = all.and_then(|all| by_tool(&all)).and_then(|tools| {
        let found = tools.into_iter().find(|(_, installs)| {
            installs
                .iter()
                .any(|it| it.install_path == install.install_path)
        });
        found.map(|(name, _)| name)
    });
    Some(Mise::Upgrade {
        mise,
        configured: configured.unwrap_or_else(|| tool.to_owned()),
    })
}

/// The release `vp i -g` would install (`resolveVitePlusInstallableLatestVersion`):
/// by the npm beside Vite+'s own Node, which honours the minimum release age.
pub(crate) async fn vite_plus_latest(package: &str, env: &Env, probe: Probe<'_>) -> Option<String> {
    let words = |args: &[&str]| args.iter().map(|&arg| arg.to_owned()).collect();
    let vp = which("vp", env)?;
    let current = probe(vp, words(&["env", "current", "--json"]), env.clone()).await?;
    let current: Value = serde_json::from_str(&current).ok()?;
    let node = &current["node"];
    let binary = Path::new(node["bin_path"].as_str()?);
    if node["installed"] != true
        || node["source"].as_str()? == "system PATH"
        || !binary.is_absolute()
    {
        return None;
    }
    let npm = binary.parent()?.join("npm");
    let latest = format!("{package}@latest");
    let args = words(&["pack", "--dry-run", "--json=false", "--global", &latest]);
    packed_version(&probe(npm, args, env.clone()).await?, package)
}

/// The version in the name of the tarball `npm pack` would write.
fn packed_version(said: &str, package: &str) -> Option<String> {
    let name = package.strip_prefix('@').unwrap_or(package);
    let prefix = format!("{}-", name.replacen('/', "-", 1));
    let version = said.trim().strip_prefix(&prefix)?.strip_suffix(".tgz")?;
    let plain = !version.is_empty() && !version.contains(char::is_whitespace);
    plain.then(|| version.to_owned())
}
