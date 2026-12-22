//! Which command starts an editor, if it is installed (`resolveEditorCommand`
//! of `shared/editor.ts`).

use std::path::{Path, PathBuf};

use talia_contracts::EditorId;
use talia_kernel::Env;
use tokio::process::Command;

use crate::host::{Host, Platform};
use crate::lookup;
use crate::run::{Ran, run};
use crate::table::{Editor, Style};

pub(crate) struct Found {
    pub(crate) command: String,
    pub(crate) base_args: &'static [&'static str],
}

fn install_names(editor: &Editor) -> Vec<&'static str> {
    match editor.id {
        EditorId::Vscode => vec!["Visual Studio Code"],
        EditorId::VscodeInsiders => vec!["Visual Studio Code - Insiders"],
        // `Antigravity.app` is the separate Hub, not the IDE.
        EditorId::Antigravity => vec!["Antigravity IDE"],
        EditorId::Idea => vec![
            "IntelliJ IDEA",
            "IntelliJ IDEA CE",
            "IntelliJ IDEA Ultimate",
        ],
        EditorId::Pycharm => vec!["PyCharm", "PyCharm CE"],
        EditorId::Rider => vec!["Rider", "JetBrains Rider"],
        EditorId::Zed => vec!["Zed", "Zed Preview", "Zed Nightly", "Zed Dev"],
        _ => vec![editor.label],
    }
}

/// Whether `entry` is `name`'s bundle, with a version or without.
fn is_bundle(entry: &str, name: &str) -> bool {
    let Some(rest) = entry.strip_suffix(".app") else {
        return false;
    };
    match rest.strip_prefix(name) {
        Some("") => true,
        // Prefix-only matches could take Insiders for stable VS Code.
        Some(version) => version.strip_prefix(' ').is_some_and(|version| {
            version.starts_with(|c: char| c.is_ascii_digit())
                && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        }),
        None => false,
    }
}

fn entries(folder: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn joined(folder: &Path, name: &str) -> String {
    folder.join(name).to_string_lossy().into_owned()
}

/// Whether the launcher is part of an IDE, whose `bin` sits beside or in
/// `resources/app`.
fn is_ide_launcher(command: &str) -> bool {
    let real = std::fs::canonicalize(command).unwrap_or_else(|_| command.into());
    let Some(install) = real.parent().and_then(Path::parent) else {
        return false;
    };
    let resources = |folder: &Path| {
        folder
            .to_string_lossy()
            .to_lowercase()
            .ends_with("/resources/app")
    };
    resources(install) || install.join("resources/app").exists()
}

/// OpenZFS's event daemon is also named zed, and the Cursor Agent CLI installs
/// a `cursor` that fails without an IDE: both say so to `--version`.
async fn is_editor_command(env: &Env, host: &Host, command: &str, zed: bool) -> bool {
    let mut probe = Command::new(command);
    probe.arg("--version").env_clear().envs(&host.env);
    match run(env, probe).await {
        Ran::Ended(ok, said) => ok && (!zed || said.starts_with(b"Zed")),
        // A slow first start after an update must not hide a working Cursor.
        Ran::TooSlow => !zed,
        Ran::Failed => false,
    }
}

/// The folders a macOS editor may be in, in upstream's order.
fn mac_candidates(host: &Host, editor: &Editor, candidates: &mut Vec<String>) {
    let names = install_names(editor);
    let command = editor.commands.first().copied().unwrap_or_default();
    let jetbrains = editor.style == Style::LineColumn;
    let zed = editor.id == EditorId::Zed;
    let mut found: Vec<(usize, String)> = Vec::new();
    for root in &host.applications {
        let mut bundles: Vec<String> = names.iter().map(|name| format!("{name}.app")).collect();
        for entry in entries(root) {
            if names.iter().any(|name| is_bundle(&entry, name)) && !bundles.contains(&entry) {
                bundles.push(entry);
            }
        }
        for bundle in bundles {
            let contents = root.join(&bundle).join("Contents");
            let channel = names.iter().position(|name| is_bundle(&bundle, name));
            let channel = channel.unwrap_or(0);
            if jetbrains || zed {
                let file = if zed { "cli" } else { command };
                found.push((channel, joined(&contents.join("MacOS"), file)));
            } else {
                let bin = contents.join("Resources/app/bin");
                found.push((channel, joined(&bin, command)));
                found.push((channel, joined(&bin, "code")));
            }
        }
    }
    // Channel before folder: a user's Preview must not shadow the system's Zed.
    if zed {
        found.sort_by_key(|(channel, _)| *channel);
    }
    candidates.extend(found.into_iter().map(|(_, path)| path));
}

pub(crate) async fn find(env: &Env, host: &Host, editor: &Editor) -> Option<Found> {
    let first = *editor.commands.first()?;
    let found = |command: String, base_args| Some(Found { command, base_args });
    let linux = host.platform == Platform::Linux;
    let zed = editor.id == EditorId::Zed;
    let cursor = editor.id == EditorId::Cursor;
    let kiro = editor.id == EditorId::Kiro;
    // OpenZFS also has a `zed`, so the bundle and `zeditor` come first.
    if !zed && !cursor {
        for command in editor.commands {
            if kiro {
                // Run the match that was looked at, not a newer one on `PATH`.
                let Some(match_) = lookup::first(host, command) else {
                    continue;
                };
                let resolved = std::path::absolute(&match_).ok()?;
                let resolved = resolved.to_string_lossy().into_owned();
                let ide = is_ide_launcher(&resolved);
                return found(resolved, if ide { &[] } else { editor.base_args });
            }
            if lookup::available(host, command) {
                return found((*command).to_owned(), editor.base_args);
            }
        }
    }

    let home = host.var("HOME").map(PathBuf::from);
    let jetbrains = editor.style == Style::LineColumn;
    let wsl = linux && (host.var("WSL_DISTRO_NAME").or(host.var("WSL_INTEROP"))).is_some();
    let mut candidates: Vec<String> = Vec::new();
    if cursor {
        candidates.extend(editor.commands.iter().map(|command| (*command).to_owned()));
    }
    let mut toolbox: Option<PathBuf> = None;
    match host.platform {
        Platform::Mac => {
            mac_candidates(host, editor, &mut candidates);
            if let Some(home) = home.as_deref().filter(|_| jetbrains) {
                let scripts = home.join("Library/Application Support/JetBrains/Toolbox/scripts");
                candidates.push(joined(&scripts, first));
                toolbox = Some(scripts);
            }
        }
        Platform::Linux => {
            let mut folders: Vec<PathBuf> = Vec::new();
            folders.extend(home.as_deref().map(|home| home.join(".local/bin")));
            folders.extend(host.system_bins.iter().cloned());
            let data = host.var("XDG_DATA_HOME").map(PathBuf::from);
            let data = data.or_else(|| home.as_deref().map(|home| home.join(".local/share")));
            if let Some(data) = data.filter(|_| jetbrains) {
                let scripts = data.join("JetBrains/Toolbox/scripts");
                folders.push(scripts.clone());
                toolbox = Some(scripts);
            }
            // Linux packages use `zeditor` because OpenZFS owns `zed`.
            let names: &[&str] = if zed { &["zeditor", "zed"] } else { &[] };
            for name in names {
                candidates.push((*name).to_owned());
                candidates.extend(folders.iter().map(|folder| joined(folder, name)));
            }
            if !zed {
                for folder in &folders {
                    candidates.extend(editor.commands.iter().map(|name| joined(folder, name)));
                }
            }
        }
    }
    if zed && host.platform == Platform::Mac {
        candidates.extend(editor.commands.iter().map(|command| (*command).to_owned()));
    }
    if let Some(folder) = &toolbox {
        // Toolbox names a script `idea1`, `idea2`… while `idea` is taken, and
        // keeps the name after the other install is removed.
        let mut numbered: Vec<String> = entries(folder)
            .into_iter()
            .filter(|entry| {
                entry.strip_prefix(first).is_some_and(|rest| {
                    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
                })
            })
            .collect();
        numbered.sort_by_key(String::len);
        candidates.extend(numbered.iter().map(|name| joined(folder, name)));
    }
    if linux && jetbrains {
        candidates.push(format!("{first}.sh"));
    }
    let probe_zed = zed;
    let mut rejected: Vec<String> = Vec::new();
    for candidate in &candidates {
        let all = (probe_zed || cursor) && candidate == first;
        let matches = match all {
            true => lookup::matches(host, candidate),
            false => Vec::from_iter(lookup::first(host, candidate)),
        };
        for resolved in &matches {
            if rejected.contains(resolved) {
                continue;
            }
            let named_zed = Path::new(candidate).file_name().is_some_and(|n| n == "zed");
            let probed = cursor || (probe_zed && named_zed);
            let accepted = !probed
                || (cursor && wsl && is_ide_launcher(resolved))
                || is_editor_command(env, host, resolved, probe_zed).await;
            if !accepted {
                rejected.push(resolved.clone());
                continue;
            }
            let command = match matches.first() == Some(resolved) {
                true => candidate.clone(),
                false => resolved.clone(),
            };
            let plain = kiro && (!linux || is_ide_launcher(resolved));
            return found(command, if plain { &[] } else { editor.base_args });
        }
    }
    None
}
