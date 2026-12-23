//! Which shell a terminal runs, where it is found and with which environment,
//! as upstream's `terminal/Manager.ts` decides it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The environment a process starts with.
pub type Environment = BTreeMap<OsString, OsString>;

const MACOS: bool = cfg!(target_os = "macos");

/// Variables of the server that a shell must not inherit, compared upper case.
const BLOCKED: [&str; 10] = [
    "PORT",
    "ELECTRON_RENDERER_PORT",
    "ELECTRON_RUN_AS_NODE",
    "TMUX",
    "TMUX_PANE",
    "STY",
    "WINDOW",
    "ZELLIJ",
    "ZELLIJ_SESSION_NAME",
    "ZELLIJ_PANE_ID",
];

/// Where `execvp` looks when there is no `PATH`.
const DEFAULT_PATH: &str = "/bin:/usr/bin";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    /// A path, or a name to look up in `PATH`.
    pub command: String,
    pub args: &'static [&'static str],
}

impl Shell {
    fn new(command: String) -> Self {
        let name = command.rsplit('/').find(|part| !part.is_empty());
        let args: &[&str] = match name.unwrap_or(&command).to_lowercase().as_str() {
            "zsh" if MACOS => &["-l", "-o", "nopromptsp"],
            "zsh" => &["-o", "nopromptsp"],
            "bash" if MACOS => &["-l"],
            _ => &[],
        };
        Self { command, args }
    }

    /// The shell as error messages name it.
    #[must_use]
    pub fn label(&self) -> String {
        let mut label = self.command.clone();
        for arg in self.args {
            label.push(' ');
            label.push_str(arg);
        }
        label
    }
}

/// JavaScript's `\s`.
fn is_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// The program of a `SHELL` value, without quotes and flags.
#[must_use]
pub fn normalize_command(value: &str) -> Option<String> {
    let trimmed = value.trim_matches(is_space);
    if trimmed.is_empty() {
        return None;
    }
    let quotes: &[char] = &['\'', '"'];
    if let Some(quote) = trimmed.chars().next().filter(|c| quotes.contains(c)) {
        let rest = &trimmed[1..];
        for (at, _) in rest.match_indices(quote) {
            let after = &rest[at + 1..];
            if after.is_empty() || after.starts_with(is_space) {
                return Some(rest[..at].to_owned()).filter(|command| !command.is_empty());
            }
        }
    }
    if trimmed.starts_with('/') && trimmed.contains(is_space) {
        // Unquoted paths are ambiguous: the longest existing file wins over
        // reading a space as the start of a flag.
        let mut ends = vec![trimmed.len()];
        let mut previous = None;
        for (at, c) in trimmed.char_indices() {
            if is_space(c) && !previous.is_some_and(is_space) {
                ends.insert(1, at);
            }
            previous = Some(c);
        }
        for end in ends {
            if Path::new(&trimmed[..end]).is_file() {
                return Some(trimmed[..end].to_owned());
            }
        }
    }
    // Up to the first space that a flag follows.
    let mut run = None;
    let mut end = trimmed.len();
    for (at, c) in trimmed.char_indices() {
        if is_space(c) {
            run.get_or_insert(at);
        } else {
            if let (Some(start), '-') = (run, c) {
                end = start;
                break;
            }
            run = None;
        }
    }
    let head = &trimmed[..end];
    let head = head.strip_prefix(quotes).unwrap_or(head);
    let head = head.strip_suffix(quotes).unwrap_or(head);
    Some(head.to_owned()).filter(|command| !command.is_empty())
}

/// The shells to try, best first. `configured` is `T3CODE_TERMINAL_SHELL`, a
/// path that may contain spaces; `server_shell` is the server's `SHELL`.
#[must_use]
pub fn candidates(configured: Option<&str>, server_shell: Option<&str>) -> Vec<Shell> {
    let configured = configured
        .map(|value| value.trim_matches(is_space))
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let requested = normalize_command(server_shell.unwrap_or("bash"));
    let own = server_shell.and_then(normalize_command);
    let fallbacks = ["/bin/zsh", "/bin/bash", "/bin/sh", "zsh", "bash", "sh"];
    let mut seen = HashSet::new();
    [configured, requested, own]
        .into_iter()
        .chain(fallbacks.map(|shell| Some(shell.to_owned())))
        .flatten()
        .map(Shell::new)
        .filter(|shell| seen.insert(shell.label()))
        .collect()
}

fn executable(path: &Path) -> bool {
    path.is_file() && rustix::fs::access(path, rustix::fs::Access::EXEC_OK).is_ok()
}

/// The file a shell's command names, looked up as the new process would: from
/// its working folder, in its `PATH`.
#[must_use]
pub fn find(command: &str, cwd: &Path, env: &Environment) -> Option<PathBuf> {
    if command.contains('/') {
        return Some(cwd.join(command)).filter(|path| executable(path));
    }
    let path = env.get(&OsString::from("PATH"));
    let path = path.map_or(DEFAULT_PATH.into(), |path| path.to_string_lossy());
    path.split(':')
        // An empty entry is the working folder.
        .map(|entry| cwd.join(entry.trim_matches('"')).join(command))
        .find(|path| executable(path))
}

/// What the environment of a new terminal is made from.
#[derive(Clone, Copy, Debug)]
pub struct EnvironmentInput<'a> {
    /// The server's own.
    pub base: &'a Environment,
    /// What the client, or the provider instance, adds.
    pub runtime: &'a BTreeMap<String, String>,
    pub unset: &'a BTreeSet<String>,
    pub home: &'a Path,
    pub thread_id: &'a str,
    pub server_version: &'a str,
    /// What opens a link in the thread's browser.
    pub browser: Option<&'a Path>,
}

/// Adds folders after what `PATH` has (`mergePathEntries`), so they shadow
/// nothing of the user's.
pub(crate) fn append_path(env: &mut Environment, folders: &[PathBuf]) {
    if folders.is_empty() {
        return;
    }
    let key = OsString::from("PATH");
    let current = env.get(&key).cloned().unwrap_or_default();
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in std::env::split_paths(&current).chain(folders.iter().cloned()) {
        if !entry.as_os_str().is_empty() && !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    if let Ok(joined) = std::env::join_paths(entries) {
        env.insert(key, joined);
    }
}

/// Programs spawned without a shell would take `~/x` for a relative path.
pub(crate) fn expand_home(name: &str, value: &str, home: &Path) -> OsString {
    if matches!(name, "CODEX_HOME" | "CLAUDE_CONFIG_DIR" | "GROK_HOME") {
        if value == "~" {
            return home.as_os_str().to_owned();
        }
        if let Some(rest) = value.strip_prefix("~/") {
            return home.join(rest).into_os_string();
        }
    }
    value.into()
}

fn blocked(name: &str) -> bool {
    let name = name.to_uppercase();
    name.starts_with("T3CODE_") || name.starts_with("VITE_") || BLOCKED.contains(&name.as_str())
}

#[must_use]
pub fn environment(input: EnvironmentInput<'_>) -> Environment {
    let mut env: Environment = input
        .base
        .iter()
        .filter(|(name, value)| {
            let name = name.to_string_lossy();
            // What turns scopes off holds for a talia started in a terminal too.
            let is_kept_back =
                name == talia_agent_scope::SWITCH && !talia_agent_scope::is_passed_on(value);
            !is_kept_back && !blocked(&name) && !input.unset.contains(name.as_ref())
        })
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();
    // The server has its launcher's identity; tools in the terminal should see
    // this one.
    env.insert("TERM_PROGRAM".into(), "t3code".into());
    env.insert("TERM_PROGRAM_VERSION".into(), input.server_version.into());
    for (name, value) in input.runtime {
        env.insert(name.into(), expand_home(name, value, input.home));
    }
    env.insert("T3CODE_THREAD_ID".into(), input.thread_id.into());
    // A `BROWSER` of the user's or the provider's wins, even an empty one, and
    // so does a provider instance that removes it.
    if let Some(browser) = input.browser
        && !input.unset.contains("BROWSER")
    {
        let name = OsString::from("BROWSER");
        env.entry(name).or_insert_with(|| browser.into());
    }

    let unset = |env: &Environment, name: &str| {
        env.get(&OsString::from(name))
            .is_none_or(|value| value.is_empty())
    };
    // launchd starts services with no locale, and shells in the C locale
    // mismeasure prompts that are not ASCII.
    if MACOS
        && ["LC_ALL", "LC_CTYPE", "LANG"]
            .iter()
            .all(|n| unset(&env, n))
    {
        env.insert("LC_CTYPE".into(), "en_US.UTF-8".into());
    }
    if unset(&env, "COLORTERM") && !input.runtime.contains_key("COLORTERM") {
        env.insert("COLORTERM".into(), "truecolor".into());
    }
    // fish 4.1+ can wait 10s at startup for a reply before a renderer can
    // answer.
    let fish = env.get(&OsString::from("fish_features"));
    let fish = fish.map(|value| value.to_string_lossy().into_owned());
    let fish = fish.unwrap_or_default();
    if !fish.contains("query-term") {
        let fish = if fish.is_empty() {
            "no-query-term".to_owned()
        } else {
            format!("{fish},no-query-term")
        };
        env.insert("fish_features".into(), fish.into());
    }
    env
}
