//! The first start: a talia server on this computer, started when there is none and brought back
//! when it ends (the web app's desktop does the same with its own, `DesktopBackendManager.ts`).
//!
//! - One that runs already is used, whoever started it: a `talia service`, another app, or one
//!   that an app which was killed left behind. None is doubled, and only one that this app started
//!   is ever stopped.
//! - Two that start at once make one server: the second ends with 78, the server's own refusal.
//! - What it prints is kept in a file that only its owner can read. No pairing link goes into it,
//!   nor into any message.

pub mod app_import;
mod keep;
pub mod sessions;
mod supervisor;
mod tailnet;
pub mod welcome;

use std::path::{Path, PathBuf};
use std::time::Duration;

pub use keep::{Made, Marker, Record, record, wanted};
pub use supervisor::{Local, Status, Supervisor};
pub use tailnet::{Left, Look, Stands, Starts};

/// As upstream: the first retry, doubled each time, up to the second.
pub const FIRST_DELAY: Duration = Duration::from_millis(500);
const LONGEST_DELAY: Duration = Duration::from_secs(10);
/// After so many starts that did not come up, it waits to be asked again.
pub const TRIES: u32 = 5;

/// Whether an address is one of this computer to itself.
#[must_use]
pub fn loopback(origin: &str) -> bool {
    ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"]
        .iter()
        .any(|start| origin.starts_with(start))
}
/// The programs that talia's service is, to the two systems' service managers.
const SERVICE_FILES: [&str; 2] = [
    "systemd/user/talia.service",
    "dev.talialabs.talia.service.plist",
];

/// The program of the server: the one beside the app's, or else the installed one.
#[must_use]
pub fn program(app: Option<&Path>, home: &Path) -> Option<PathBuf> {
    let beside = app
        .and_then(Path::parent)
        .map(|folder| folder.join("talia"));
    let installed = home.join(".local/share/talia-app/talia");
    // An app in `~/.local/bin` has the terminal's command beside it, which is followed.
    let link = crate::command_link::link_of(home);
    beside
        .into_iter()
        .map(|program| crate::command_link::behind(&link, &program))
        .chain([installed])
        .find(|program| program.is_file() && Some(program.as_path()) != app)
}

/// How long to wait before the next start, when `failed` starts in a row did not come up. None:
/// it is not started again until somebody asks.
#[must_use]
pub fn restart_after(failed: u32, first: Duration) -> Option<Duration> {
    if failed >= TRIES {
        return None;
    }
    let delay = first.saturating_mul(1 << failed.saturating_sub(1).min(16));
    Some(delay.min(LONGEST_DELAY))
}

/// Whether a `talia service` of this data folder is installed. Then the app starts none of its
/// own: the service would find its folder taken.
#[must_use]
pub fn service_installed(home: &Path, config_home: Option<&Path>, base_dir: &Path) -> bool {
    let config = config_home.map_or_else(|| home.join(".config"), Path::to_owned);
    let [systemd, launchd] = SERVICE_FILES;
    let files = [
        config.join(systemd),
        home.join("Library/LaunchAgents").join(launchd),
    ];
    let Some(folder) = base_dir.to_str() else {
        return false;
    };
    files
        .iter()
        .any(|file| std::fs::read_to_string(file).is_ok_and(|text| names(&text, folder)))
}

/// Whether a service's file has this folder in it, and not only one whose path begins the same.
fn names(text: &str, folder: &str) -> bool {
    let ends = |next: Option<char>| {
        next.is_none_or(|next| next.is_whitespace() || "\"'<>=".contains(next))
    };
    // As systemd's file and launchd's write a path.
    let systemd = folder
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    let launchd = folder
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    [folder, &systemd, &launchd].into_iter().any(|path| {
        text.match_indices(path).any(|(at, _)| {
            let after = &text[at + path.len()..];
            let after = after.strip_prefix('/').unwrap_or(after);
            ends(text[..at].chars().next_back()) && ends(after.chars().next())
        })
    })
}

/// The link in what `talia pair` printed. It works once and is a secret.
#[must_use]
pub fn pairing_url(printed: &str) -> Option<&str> {
    printed
        .lines()
        .find_map(|line| line.strip_prefix("Pairing URL: "))
}

/// The last lines to show of what a server said, without any that may hold a secret.
#[must_use]
pub fn shown_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    const MOST: usize = 6;
    const LENGTH: usize = 200;
    let secret = |line: &str| {
        let line = line.to_ascii_lowercase();
        line.contains("token") || line.contains("pairing url") || line.contains("app link")
    };
    let mut shown: Vec<String> = { lines.into_iter() }
        .map(str::trim)
        .filter(|line| !line.is_empty() && !secret(line))
        .map(|line| line.chars().take(LENGTH).collect())
        .collect();
    // Each try to start says the same.
    shown.dedup();
    shown.split_off(shown.len().saturating_sub(MOST))
}

/// The errors of the server's own log, which lines are `<time> ERROR <what>`.
#[must_use]
pub fn log_errors(log: &str) -> Vec<String> {
    shown_lines(log.lines().filter_map(|line| {
        let (_, rest) = line.split_once(' ')?;
        rest.trim_start().strip_prefix("ERROR ")
    }))
}

#[cfg(test)]
mod tests;
