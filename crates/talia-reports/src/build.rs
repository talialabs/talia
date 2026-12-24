//! Which talia this is, and on what: only words this file knows.

use std::path::Path;

/// The build of the program that runs.
pub fn running() -> String {
    let program = std::env::current_exe().and_then(std::fs::canonicalize);
    let folder = program.ok().and_then(|it| it.parent().map(Path::to_owned));
    let version = folder.and_then(|it| std::fs::read_to_string(it.join("VERSION")).ok());
    version_in(version.as_deref().unwrap_or_default())
}

/// The release and commit that a package's `VERSION` names. A line that is
/// written otherwise is left out.
pub fn version_in(text: &str) -> String {
    let line = |name: &str| text.lines().find_map(|line| line.strip_prefix(name));
    let release = line("release ").map(str::trim).filter(|it| {
        let known = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+');
        (1..=40).contains(&it.len()) && it.chars().all(known)
    });
    let commit = line("talia ")
        .map(str::trim)
        .filter(|it| (4..=40).contains(&it.len()) && it.chars().all(|c| c.is_ascii_hexdigit()));
    match (release, commit) {
        (Some(release), Some(commit)) => format!("{release} ({commit})"),
        (Some(one), None) | (None, Some(one)) => one.to_owned(),
        (None, None) => "unknown".to_owned(),
    }
}

/// `linux x86_64`
pub fn system() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}
