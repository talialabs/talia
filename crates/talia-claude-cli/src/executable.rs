//! Finding the `claude` executable and reading its version.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

use crate::options::Env;

/// Upstream's limit on `claude --version`.
pub const VERSION_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum VersionError {
    #[error("Claude Code executable could not be started: {0}")]
    Spawn(#[from] std::io::Error),
    #[error("Claude Code --version did not finish in time")]
    Timeout,
    #[error("Claude Code --version failed: {output}")]
    Failed { code: Option<i32>, output: String },
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// Looks a name up on the `PATH` of `env`; a path is returned if it is an
/// executable file.
pub fn find_on_path(name: &str, env: &Env) -> Option<PathBuf> {
    if name.contains('/') {
        let path = PathBuf::from(name);
        return is_executable(&path).then_some(path);
    }
    let path = env.get(std::ffi::OsStr::new("PATH"))?;
    std::env::split_paths(path)
        .map(|directory| {
            if directory.as_os_str().is_empty() {
                Path::new(".").join(name)
            } else {
                directory.join(name)
            }
        })
        .find(|candidate| is_executable(candidate))
}

/// The first `x.y.z` in the text, with or without a leading `v`.
pub fn parse_version(text: &str) -> Option<String> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let mut previous = None;
    for (at, c) in text.char_indices() {
        let boundary = !previous.is_some_and(is_word);
        previous = Some(c);
        if !boundary {
            continue;
        }
        let start = if c == 'v' { at + 1 } else { at };
        let mut end = start;
        let mut parts = 0;
        while parts < 3 {
            let length = digits(&text[end..]);
            if length == 0 {
                break;
            }
            end += length;
            parts += 1;
            if parts < 3 {
                if !text[end..].starts_with('.') {
                    break;
                }
                end += 1;
            }
        }
        if parts == 3 && !text[end..].chars().next().is_some_and(is_word) {
            return Some(text[start..end].to_owned());
        }
    }
    None
}

/// Compares two `x.y.z` versions; anything unreadable counts as zero.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let parts = |v: &str| {
        let mut parts = v.split('.').map(|part| part.parse::<u64>().unwrap_or(0));
        [(); 3].map(|()| parts.next().unwrap_or(0))
    };
    parts(a).cmp(&parts(b))
}

/// Runs `claude --version`. `None` when it succeeds but names no version.
pub async fn version(executable: &str, env: &Env) -> Result<Option<String>, VersionError> {
    version_in(executable, env, None).await
}

/// [`version`] run in a directory: a `claude` wrapper may refuse some.
pub async fn version_in(
    executable: &str,
    env: &Env,
    cwd: Option<&Path>,
) -> Result<Option<String>, VersionError> {
    let mut command = if crate::command::is_script(executable) {
        let mut command = Command::new("node");
        command.arg(executable);
        command
    } else {
        Command::new(executable)
    };
    command
        .arg("--version")
        .env_clear()
        .envs(env)
        .env("MISE_OFFLINE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let output = tokio::time::timeout(VERSION_TIMEOUT, command.output())
        .await
        .map_err(|_| VersionError::Timeout)??;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !output.status.success() {
        return Err(VersionError::Failed {
            code: output.status.code(),
            output: text.trim().to_owned(),
        });
    }
    Ok(parse_version(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_found_between_word_boundaries() {
        assert_eq!(
            parse_version("2.1.353 (Claude Code)").as_deref(),
            Some("2.1.353")
        );
        assert_eq!(parse_version("claude v1.0.0\n").as_deref(), Some("1.0.0"));
        assert_eq!(
            parse_version("node18.2.1 then 3.4.5").as_deref(),
            Some("3.4.5")
        );
        assert_eq!(parse_version("2.1").as_deref(), None);
    }

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(compare_versions("2.1.9", "2.1.10"), Ordering::Less);
        assert_eq!(compare_versions("2.1.111", "2.1.111"), Ordering::Equal);
    }
}
