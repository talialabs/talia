//! The `PATH` of the user's login shell (`fixPath`, `os-jank.ts`): a server
//! started without a terminal, as a service or from a desktop entry, has not
//! seen what the profile puts there, and would not find a `claude` or a `codex`.
//! The environment of a running program cannot be changed without `unsafe`, so
//! the program runs again in its place with the new one, before anything has
//! read it. What a shell names later is taken up by [`crate::path_reread`],
//! for which the new `PATH` also gets names that lead nowhere yet.

use std::collections::HashMap;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use talia_mcp::{account_shell, read_variables_within};
use talia_prims::SystemClock;

use crate::path_reread;

/// What is read of the login shell. `__MISE_DIFF` is mise's record of the
/// folders it put on `PATH` and travels with it; a JDK that only the profile
/// knows is where `JAVA_HOME` says. A service reads no profile, yet feature
/// flags belong where users export them.
const NAMES: [&str; 5] = [
    "PATH",
    "__MISE_DIFF",
    "FNM_MULTISHELL_PATH",
    "JAVA_HOME",
    "T3CODE_FEATURE_FLAGS",
];
pub(crate) const LIMIT: Duration = Duration::from_secs(5);
/// A profile can be slow only while the machine boots: waited for once.
const SLOW_LIMIT: Duration = Duration::from_secs(20);
/// Names the process that has read the shell. A program run in its place keeps
/// its id; a talia started from a terminal of this one reads again.
const READ_BY: &str = "TALIA_LOGIN_PATH_READ";

/// Runs the program again with what the login shell adds, and returns only
/// when there is nothing to add or that failed. `carry` gives the next run what
/// this one can learn only once.
pub fn take_up(
    state_dir: &Path,
    carry: impl FnOnce(&mut Command) -> io::Result<()>,
) -> io::Result<()> {
    let own = std::process::id().to_string();
    if std::env::var(READ_BY).is_ok_and(|by| by == own) {
        return Ok(());
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let set = |name: &str| {
        let value = std::env::var(name).ok();
        let value = match name {
            "PATH" => value.map(|path| path_reread::without_links(&path)),
            _ => value,
        };
        value.filter(|value| !value.is_empty())
    };
    let account = account_shell();
    let mut read = runtime.block_on(read_shell(set("SHELL"), account.clone()));
    if let Some(path) = read.get_mut("PATH") {
        *path = path_reread::without_links(path);
    }
    let launchd = match cfg!(target_os = "macos") && !read.contains_key("PATH") {
        true => runtime.block_on(launchd_path()),
        false => None,
    };
    let home = set("HOME").or_else(|| {
        let home = std::env::home_dir()?;
        Some(home.to_str()?.to_owned()).filter(|home| !home.is_empty())
    });
    let folders = cli_folders(home.as_deref());
    let found = read.get("PATH").cloned().or_else(|| launchd.clone());
    let mut changes = changes(&set, &read, launchd, &folders);
    if let Some(folder) = path_reread::folder_for(state_dir) {
        add_names(&mut changes, set("PATH"), found.as_deref(), &folder);
    }
    // After the parent's links have been read.
    path_reread::clear(state_dir);
    if set("HOME").is_none()
        && let Some(home) = home
    {
        changes.push(("HOME", home));
    }
    // Service accounts have `nologin` or `false` to keep people out.
    let usable = |shell: &String| !shell.ends_with("/nologin") && !shell.ends_with("/false");
    if set("SHELL").is_none()
        && let Some(shell) = account.filter(usable)
    {
        changes.push(("SHELL", shell));
    }
    if changes.is_empty() {
        return Ok(());
    }
    let mut arguments = std::env::args_os();
    let mut again = Command::new(std::env::current_exe()?);
    if let Some(name) = arguments.next() {
        again.arg0(name);
    }
    again.args(arguments).envs(changes).env(READ_BY, own);
    carry(&mut again)?;
    Err(again.exec())
}

/// Puts the names of `folder` into the `PATH` to be set, or the one inherited.
pub(crate) fn add_names(
    changes: &mut Vec<(&'static str, String)>,
    inherited: Option<String>,
    found: Option<&str>,
    folder: &Path,
) {
    let changed = changes.iter().find(|(name, _)| *name == "PATH");
    let path = changed.map(|(_, path)| path.clone()).or(inherited);
    let path = path.and_then(|path| path_reread::start_path(&path, found, folder));
    if let Some(path) = path {
        changes.retain(|(name, _)| *name != "PATH");
        changes.insert(0, ("PATH", path));
    }
}

/// `listLoginShellCandidates`: `SHELL`, the account's, then the system's own.
pub(crate) fn candidates(set: Option<String>, account: Option<String>) -> Vec<String> {
    let system = match cfg!(target_os = "macos") {
        true => "/bin/zsh",
        false => "/bin/bash",
    };
    let mut candidates: Vec<String> = Vec::new();
    for shell in [set, account, Some(system.to_owned())]
        .into_iter()
        .flatten()
    {
        let shell = shell.trim().to_owned();
        if !shell.is_empty() && !candidates.contains(&shell) {
            candidates.push(shell);
        }
    }
    candidates
}

/// What the first of the user's shells that names a `PATH` has.
pub(crate) async fn read_shell(
    set: Option<String>,
    account: Option<String>,
) -> HashMap<String, String> {
    let candidates = candidates(set, account);
    let names = NAMES.map(str::to_owned);
    let clock = SystemClock::new();
    let mut waited = false;
    for shell in &candidates {
        let shell = Path::new(shell);
        let mut read = read_variables_within(shell, &names, &clock, LIMIT).await;
        if read.is_none() && !waited {
            waited = true;
            read = read_variables_within(shell, &names, &clock, SLOW_LIMIT).await;
        }
        if let Some(read) = read.filter(|read| read.contains_key("PATH")) {
            return read;
        }
    }
    HashMap::new()
}

/// `launchctl getenv PATH`.
async fn launchd_path() -> Option<String> {
    let run = tokio::process::Command::new("/bin/launchctl")
        .args(["getenv", "PATH"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let clock = SystemClock::new();
    let output = talia_prims::clock::timeout(&clock, Duration::from_secs(2), run).await?;
    let output = output.ok().filter(|output| output.status.success())?;
    let path = String::from_utf8(output.stdout).ok()?;
    Some(path.trim().to_owned()).filter(|path| !path.is_empty())
}

/// Where command line programs usually are, for when no shell answers.
fn cli_folders(home: Option<&str>) -> Vec<String> {
    let brew = match cfg!(target_os = "macos") {
        true => "/opt/homebrew/bin",
        false => "/home/linuxbrew/.linuxbrew/bin",
    };
    let own = home.map(|home| format!("{home}/.local/bin"));
    [
        Some(brew.to_owned()),
        Some("/usr/local/bin".to_owned()),
        own,
    ]
    .into_iter()
    .flatten()
    .filter(|folder| Path::new(folder).is_dir())
    .collect()
}

/// `mergePathEntries`: the folders of both, each once, `first` ahead.
fn merge(first: &str, then: &str) -> String {
    let mut merged: Vec<&str> = Vec::new();
    for folder in first.split(':').chain(then.split(':')) {
        if !folder.is_empty() && !merged.contains(&folder) {
            merged.push(folder);
        }
    }
    merged.join(":")
}

/// `applyLoginShellEnvironment` and its fallbacks: the variables to set, given
/// what is set, what the shell printed and what else can be tried.
pub(crate) fn changes(
    set: &dyn Fn(&str) -> Option<String>,
    read: &HashMap<String, String>,
    launchd: Option<String>,
    folders: &[String],
) -> Vec<(&'static str, String)> {
    let shell_path = read.get("PATH").cloned();
    let inherited = set("PATH").unwrap_or_default();
    // fnm gives every shell a folder of its own; the one of an earlier shell goes.
    let multishell = shell_path
        .as_ref()
        .and_then(|_| read.get("FNM_MULTISHELL_PATH"));
    let stale = multishell.and_then(|new| set("FNM_MULTISHELL_PATH").filter(|old| old != new));
    let kept = |path: &str| match &stale {
        Some(stale) => path
            .split(':')
            .filter(|folder| {
                folder != stale
                    && !folder
                        .strip_prefix(stale.as_str())
                        .is_some_and(|below| below.starts_with('/'))
            })
            .collect::<Vec<_>>()
            .join(":"),
        None => path.to_owned(),
    };
    let found = shell_path.clone().or(launchd);
    let mut path = merge(
        &kept(found.as_deref().unwrap_or_default()),
        &kept(&inherited),
    );
    if found.is_none() {
        path = merge(&path, &folders.join(":"));
    }
    let mut changes = Vec::new();
    if !path.is_empty() && path != inherited {
        changes.push(("PATH", path));
    }
    let mut take = |name: &'static str, value: Option<&String>| {
        if let Some(value) = value.filter(|value| set(name).as_ref() != Some(value)) {
            changes.push((name, value.clone()));
        }
    };
    take(
        "__MISE_DIFF",
        shell_path.as_ref().and_then(|_| read.get("__MISE_DIFF")),
    );
    take("FNM_MULTISHELL_PATH", multishell);
    for name in ["JAVA_HOME", "T3CODE_FEATURE_FLAGS"] {
        if set(name).is_none() {
            take(name, read.get(name));
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|&(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    fn changed(
        set: &[(&str, &str)],
        read: &[(&str, &str)],
        launchd: Option<&str>,
    ) -> Vec<(&'static str, String)> {
        let set = map(set);
        let folders = ["/usr/local/bin".to_owned()];
        changes(
            &|name| set.get(name).cloned(),
            &map(read),
            launchd.map(str::to_owned),
            &folders,
        )
    }

    #[test]
    fn the_shells_folders_come_first_and_each_is_there_once() {
        let set = [("PATH", "/own:/usr/bin")];
        let read = [
            ("PATH", "/me/bin:/usr/bin"),
            ("JAVA_HOME", "/jdk"),
            ("__MISE_DIFF", "d"),
        ];
        assert_eq!(
            changed(&set, &read, None),
            [
                ("PATH", "/me/bin:/usr/bin:/own".to_owned()),
                ("__MISE_DIFF", "d".to_owned()),
                ("JAVA_HOME", "/jdk".to_owned()),
            ]
        );
        // What is already so is not set again, and a JDK of one's own stays.
        let set = [("PATH", "/me/bin:/usr/bin"), ("JAVA_HOME", "/mine")];
        let read = [("PATH", "/me/bin"), ("JAVA_HOME", "/jdk")];
        assert!(changed(&set, &read, None).is_empty());
    }

    #[test]
    fn without_a_shell_the_usual_folders_are_added_last() {
        let set = [("PATH", "/usr/bin")];
        assert_eq!(
            changed(&set, &[], None),
            [("PATH", "/usr/bin:/usr/local/bin".to_owned())]
        );
        assert_eq!(
            changed(&set, &[], Some("/from/launchd")),
            [("PATH", "/from/launchd:/usr/bin".to_owned())]
        );
    }

    #[test]
    fn the_folder_of_an_earlier_fnm_shell_is_dropped() {
        let set = [
            ("PATH", "/fnm/1/bin:/fnm/10:/usr/bin"),
            ("FNM_MULTISHELL_PATH", "/fnm/1"),
        ];
        let read = [
            ("PATH", "/fnm/2/bin:/fnm/1/bin"),
            ("FNM_MULTISHELL_PATH", "/fnm/2"),
        ];
        assert_eq!(
            changed(&set, &read, None),
            [
                ("PATH", "/fnm/2/bin:/fnm/10:/usr/bin".to_owned()),
                ("FNM_MULTISHELL_PATH", "/fnm/2".to_owned()),
            ]
        );
    }
}
