//! How to type one of talia's own commands (`cli/invocation.ts`), for what a
//! command or the server tells a person to run.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

/// Where `sudo` looks for programs.
const ROOT_PATHS: &[&str] = &[
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];

/// The command that runs `talia browser setup` as root (`resolveRootCliCommand`):
/// `executable` is this program, `path` the `PATH` of who types it, which `sudo`
/// forgets.
#[must_use]
pub fn browser_setup_command(executable: &Path, path: &str, args: &[&str]) -> String {
    let system = ROOT_PATHS
        .iter()
        .any(|directory| executable.starts_with(directory));
    let on_path = std::env::split_paths(path)
        .map(|directory| directory.join("talia"))
        .find(|file| {
            std::fs::metadata(file)
                .is_ok_and(|info| info.is_file() && info.permissions().mode() & 0o111 != 0)
        });
    let ours = on_path.filter(|found| {
        let real = |file: &Path| std::fs::canonicalize(file).ok();
        real(found).is_some_and(|found| Some(found) == real(executable))
    });
    let (program, launcher) = match ours {
        Some(found) => {
            let relative =
                !path.is_empty() && path.split(':').any(|entry| !Path::new(entry).is_absolute());
            let hidden = system
                && !ROOT_PATHS
                    .iter()
                    .any(|directory| found.parent() == Some(Path::new(directory)));
            if relative || hidden {
                let found = std::path::absolute(&found).unwrap_or(found);
                (shell_word(&found.to_string_lossy()), false)
            } else {
                ("talia".to_owned(), false)
            }
        }
        None => (shell_word(&executable.to_string_lossy()), true),
    };
    let mut command = format!("{program} browser setup");
    for arg in args {
        command.push(' ');
        command.push_str(&shell_word(arg));
    }
    if launcher || system {
        format!("sudo {command}")
    } else {
        format!("sudo env \"PATH=$PATH\" {command}")
    }
}

/// `value` as one word of a POSIX shell.
#[must_use]
pub fn shell_word(value: &str) -> String {
    let plain = |at: char| at.is_ascii_alphanumeric() || "_@%+=:,./-".contains(at);
    if !value.is_empty() && value.chars().all(plain) {
        return value.to_owned();
    }
    format!("'{}'", value.replace('\'', r#"'"'"'"#))
}
