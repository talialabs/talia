//! What upstream knows about the host's paths: `pathExpansion.ts`,
//! `shared/path.ts`, `hostDrivePath.ts` and `isWithinRoot`.

use std::process::Stdio;
use std::time::Duration;

use talia_prims::Clock;

use crate::node_path;

/// `expandHomePath`.
pub(crate) fn expand_home(value: &str, home: &str) -> String {
    if value == "~" {
        return home.to_owned();
    }
    match value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        Some(rest) => node_path::join(home, rest),
        None => value.to_owned(),
    }
}

fn is_separator(character: char) -> bool {
    matches!(character, '/' | '\\')
}

/// Two leading separators name a UNC or device path on Windows.
pub(crate) fn is_network_path(value: &str) -> bool {
    let mut characters = value.chars();
    characters.next().is_some_and(is_separator) && characters.next().is_some_and(is_separator)
}

fn is_windows_drive_path(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes.get(2), None | Some(b'/' | b'\\'))
}

pub(crate) fn is_windows_absolute(value: &str) -> bool {
    value.starts_with("\\\\") || is_windows_drive_path(value)
}

pub(crate) fn is_explicit_relative(value: &str) -> bool {
    matches!(value, "." | "..")
        || ["./", "../", ".\\", "..\\"]
            .iter()
            .any(|prefix| value.starts_with(prefix))
}

/// `KnownWorkspaces.isWithinRoot` for two absolute paths.
pub(crate) fn is_within(candidate: &str, root: &str) -> bool {
    let relative = node_path::relative(root, candidate);
    relative != ".." && !relative.starts_with("../")
}

/// `toHostDrivePath` on Linux: under WSL, `wslpath` knows where a drive is
/// mounted. Anywhere else the program does not exist and the path stays.
pub(crate) async fn to_host_path(clock: &dyn Clock, requested: &str) -> String {
    if !is_windows_drive_path(requested) || requested.contains('\0') {
        return requested.to_owned();
    }
    let output = tokio::process::Command::new("wslpath")
        .arg("-u")
        .arg(requested)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let found = talia_prims::clock::timeout(clock, Duration::from_secs(1), output).await;
    let Some(Ok(output)) = found else {
        return requested.to_owned();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let linux = text.strip_suffix('\n').unwrap_or(&text);
    if linux.starts_with('/') {
        linux.to_owned()
    } else {
        requested.to_owned()
    }
}

/// `opensWindowsDrivePaths`: whether a drive path such as `C:\\x` leads to a file
/// here. On Linux only when `wslpath` maps a drive's root, whatever the kernel
/// calls itself. `program` is `wslpath`. It waits, so it is for the start only.
pub(crate) fn opens_drive_paths(program: &std::ffi::OsStr) -> bool {
    if !cfg!(target_os = "linux") {
        return cfg!(target_os = "windows");
    }
    let mut command = std::process::Command::new(program);
    command.args(["-u", "C:\\"]);
    command.stdin(Stdio::null()).stderr(Stdio::null());
    let (send, answer) = std::sync::mpsc::channel();
    // A `wslpath` that hangs keeps its thread, and the start goes on.
    std::thread::spawn(move || send.send(command.output()));
    let found = answer.recv_timeout(Duration::from_secs(1));
    matches!(found, Ok(Ok(output)) if output.stdout.starts_with(b"/"))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::opens_drive_paths;

    #[test]
    fn drive_paths_open_only_where_wslpath_maps_a_drive() {
        let folder = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            let program = folder.path().join(name);
            std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
            let run = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(&program, run).unwrap();
            program.into_os_string()
        };
        assert!(opens_drive_paths(&script("wsl", "echo /mnt/c/")));
        assert!(!opens_drive_paths(&script("refuses", "exit 1")));
        assert!(!opens_drive_paths(folder.path().join("none").as_os_str()));
    }
}
