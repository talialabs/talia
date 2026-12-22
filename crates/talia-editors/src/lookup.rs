//! Finding a command on `PATH` (`resolveCommandPaths` of `shared/shell.ts`).

use std::ffi::OsStr;
use std::path::Path;

use rustix::fs::{Access, access};

use crate::host::Host;

fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
        && access(path, Access::EXEC_OK).is_ok()
}

/// Every file `command` names, in the order of `PATH`; `command` itself if it is
/// a path.
pub(crate) fn matches(host: &Host, command: &str) -> Vec<String> {
    if command.contains('/') {
        return Vec::from_iter(is_executable(Path::new(command)).then(|| command.to_owned()));
    }
    let Some(path) = host.env.get(OsStr::new("PATH")).filter(|p| !p.is_empty()) else {
        return Vec::new();
    };
    let mut seen = Vec::new();
    let mut found = Vec::new();
    for folder in std::env::split_paths(path) {
        if seen.contains(&folder) {
            continue;
        }
        // An empty entry, like ".", is the folder the server is in.
        let candidate = match folder.as_os_str().is_empty() || folder == Path::new(".") {
            true => Path::new(command).to_owned(),
            false => folder.join(command),
        };
        if is_executable(&candidate) {
            found.push(candidate.to_string_lossy().into_owned());
        }
        seen.push(folder);
    }
    found
}

pub(crate) fn first(host: &Host, command: &str) -> Option<String> {
    matches(host, command).into_iter().next()
}

pub(crate) fn available(host: &Host, command: &str) -> bool {
    first(host, command).is_some()
}
