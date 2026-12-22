//! Variables of the user's login shell, for the `${NAME}`s of the user's MCP
//! servers that the server's own environment does not have
//! (`readLoginShellVariables`, `os-jank.ts`, and the capture command of
//! `shared/shell.ts`): a server started without a terminal has not seen what
//! the profile exports.
//!
//! What is read is a credential as often as not: it goes into the map this
//! returns and nowhere else, and a log line names the shell only.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use process_wrap::tokio::{CommandWrap, ProcessSession};
use rustix::process::{Pid, Signal, kill_process_group};
use talia_prims::Clock;
use talia_prims::clock::timeout;
use talia_provider::McpTools;
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;

use crate::agent_tools;

const TIMEOUT: Duration = Duration::from_secs(5);

/// Finds `printenv` before the profile can lose the `PATH` it is on.
const LOOKUP_PRINTENV: &str = r#"/bin/sh -c 'command -v printenv || { [ -n "$1" ] && PATH="$1" command -v printenv; } || printf %s /usr/bin/printenv' t3"#;

/// The shell of the person the server runs as: `SHELL`, else what the password
/// file says, else bash.
#[must_use]
pub fn login_shell() -> Option<PathBuf> {
    let set = std::env::var("SHELL").ok();
    let set = set
        .map(|shell| shell.trim().to_owned())
        .filter(|it| !it.is_empty());
    let found = set.or_else(account_shell);
    Some(found.map_or_else(|| PathBuf::from("/bin/bash"), PathBuf::from))
}

/// The shell the password file names for the person the server runs as.
#[must_use]
pub fn account_shell() -> Option<String> {
    let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
    shell_of(&passwd, rustix::process::getuid().as_raw())
}

fn shell_of(passwd: &str, user: u32) -> Option<String> {
    let user = user.to_string();
    let line = passwd
        .lines()
        .find(|line| line.split(':').nth(2) == Some(user.as_str()))?;
    let shell = line.split(':').nth(6)?.trim();
    (!shell.is_empty()).then(|| shell.to_owned())
}

/// A name the capture command can hold. One that does not fit makes upstream
/// read nothing at all.
fn capturable(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn start(name: &str) -> String {
    format!("__T3CODE_ENV_{name}_START__")
}

fn end(name: &str) -> String {
    format!("__T3CODE_ENV_{name}_END__")
}

/// The server's `PATH` with each folder made absolute, quoted for `shell`.
fn inherited_path(path: &str, cwd: &Path, fish: bool) -> String {
    let folders: Vec<String> = path
        .split(':')
        .filter(|folder| !folder.is_empty())
        .map(|folder| cwd.join(folder).display().to_string())
        .collect();
    let joined = folders.join(":");
    if fish {
        joined.replace('\\', r"\\").replace('\'', r"\'")
    } else {
        joined.replace('\'', r"'\''")
    }
}

/// `buildEnvironmentCaptureCommand`: prints each variable between two marks.
/// Every name is [`capturable`].
fn capture_command(shell: &Path, names: &[String], path: &str) -> String {
    let executable = shell.file_name().and_then(|name| name.to_str());
    let executable = executable.unwrap_or_default().to_ascii_lowercase();
    let debug_traps = matches!(executable.as_str(), "bash" | "zsh" | "sh" | "ksh" | "ksh93");
    let posix = debug_traps || matches!(executable.as_str(), "dash" | "ash");
    let fish = executable == "fish";
    let nushell = executable.starts_with("nu");
    let cwd = std::env::current_dir().unwrap_or_default();
    let (assignment, or_else) = if fish {
        ("set -l __T3CODE_PRINTENV (", "; or ")
    } else {
        ("__T3CODE_PRINTENV=$(", " || ")
    };
    let lookup = format!(
        "{assignment}{LOOKUP_PRINTENV} '{}'); ",
        inherited_path(path, &cwd, fish)
    );
    let capture: Vec<String> = names
        .iter()
        .map(|name| {
            if nushell {
                let value = format!(
                    "if $env.{name}? == null {{ '' }} else if \
                     $env.ENV_CONVERSIONS?.{name}?.to_string? != null {{ \
                     $env.{name} | do $env.ENV_CONVERSIONS.{name}.to_string $env.{name} \
                     }} else {{ $env.{name}? | default '' }}"
                );
                return format!(
                    "print '{}'; print ({value}); print '{}'",
                    start(name),
                    end(name)
                );
            }
            // A digit-led name is not a shell variable but can still be exported.
            let guard = if name.starts_with(|c: char| c.is_ascii_digit()) {
                String::new()
            } else if fish {
                format!("not set -q {name}; or ")
            } else {
                format!("! \\test -R {name} 2>/dev/null && \\test -z \"${{{name}+x}}\" || ")
            };
            let print = if posix || fish {
                format!("{guard}printenv {name}{or_else}\"$__T3CODE_PRINTENV\" {name}{or_else}true")
            } else {
                format!("printenv {name} || true")
            };
            format!(
                "printf '%s\\n' '{}'; {print}; printf '%s\\n' '{}'",
                start(name),
                end(name)
            )
        })
        .collect();
    let capture = capture.join("; ");
    let command = if posix || fish {
        lookup + &capture
    } else {
        capture
    };
    if debug_traps {
        // A DEBUG trap that echoes each command would print the marks.
        format!("(trap - DEBUG) 2>/dev/null && trap - DEBUG; {command}")
    } else {
        command
    }
}

/// `extractEnvironmentValue`.
fn value_of(output: &str, name: &str) -> Option<String> {
    let start = start(name);
    let from = output.find(&start)? + start.len();
    let end = end(name);
    // The end mark is only a line of its own; the same text may be in the value.
    let mut searched = from;
    let close = loop {
        let at = searched + output[searched..].find(&end)?;
        let after = &output[at + end.len()..];
        let starts_line = output[from..at].ends_with('\n');
        let ends_line = after.is_empty() || after.starts_with('\n') || after.starts_with("\r\n");
        if starts_line && ends_line {
            break at - 1;
        }
        searched = at + 1;
    };
    let value = &output[from..close];
    let value = value.strip_suffix('\r').unwrap_or(value);
    let value = value
        .strip_prefix("\r\n")
        .or_else(|| value.strip_prefix('\n'))
        .unwrap_or(value);
    (!value.is_empty()).then(|| value.to_owned())
}

/// The values of the variables the servers name and `variables` lacks, from the
/// login shell. Read each time, so a token that changed in the profile reaches
/// whoever asks next.
pub(crate) async fn referenced(
    tools: &McpTools,
    variables: fn(&str) -> Option<String>,
    login_shell: fn() -> Option<PathBuf>,
    clock: &dyn Clock,
) -> HashMap<String, String> {
    let mut unset = agent_tools::reference_names(tools);
    unset.retain(|name| variables(name).is_none());
    match login_shell() {
        Some(shell) if !unset.is_empty() => read_variables(&shell, &unset, clock).await,
        _ => HashMap::new(),
    }
}

/// The process group of a shell that has not ended: a lookup that times out or
/// is dropped midway takes what the profile started with it.
struct Unfinished(Option<Pid>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(group) = self.0.take() {
            let _gone = kill_process_group(group, Signal::KILL);
        }
    }
}

/// The named variables as the login shell has them. Nothing when the shell
/// cannot be run, fails, takes longer than five seconds, or a name is not one a
/// shell can be asked for. Variables it does not have or has empty are left out.
pub async fn read_variables(
    shell: &Path,
    names: &[String],
    clock: &dyn Clock,
) -> HashMap<String, String> {
    let read = read_variables_within(shell, names, clock, TIMEOUT).await;
    read.unwrap_or_default()
}

/// [`read_variables`] with a limit of the caller's. `None` when the shell took
/// longer than that, which a profile can while the machine boots.
pub async fn read_variables_within(
    shell: &Path,
    names: &[String],
    clock: &dyn Clock,
    limit: Duration,
) -> Option<HashMap<String, String>> {
    if names.is_empty() {
        return Some(HashMap::new());
    }
    let shell_name = shell.display();
    if !names.iter().all(|name| capturable(name)) {
        tracing::warn!(shell = %shell_name, "a variable name cannot be asked of a shell");
        return Some(HashMap::new());
    }
    let path = std::env::var("PATH").unwrap_or_default();
    let mut command = Command::new(shell);
    command
        .arg("-ilc")
        .arg(capture_command(shell, names, &path))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // A session of its own, as upstream's detached spawn has. With only a group
    // of its own an interactive shell is a background job of the terminal the
    // server was started on, and stops itself.
    let mut command = CommandWrap::from(command);
    let mut child = match command.wrap(ProcessSession).spawn() {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!(shell = %shell_name, %error, "could not run the login shell");
            return Some(HashMap::new());
        }
    };
    // Declared after the child, so dropped before it: the group's id is still
    // the child's while it is killed.
    let mut unfinished = Unfinished(
        child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw),
    );
    let stdout = child.stdout().take();
    let read = async {
        let mut output = Vec::new();
        if let Some(mut stdout) = stdout {
            stdout.read_to_end(&mut output).await?;
        }
        let status = child.wait().await?;
        // What a profile leaves running after its shell ended is its business.
        unfinished.0 = None;
        Ok::<_, std::io::Error>((status, output))
    };
    let (status, output) = match timeout(clock, limit, read).await {
        Some(Ok(done)) => done,
        Some(Err(error)) => {
            tracing::warn!(shell = %shell_name, %error, "could not read from the login shell");
            return Some(HashMap::new());
        }
        None => {
            tracing::warn!(shell = %shell_name, "could not read the login shell's variables in time");
            return None;
        }
    };
    if !status.success() {
        tracing::warn!(shell = %shell_name, code = status.code(), "the login shell failed");
        return Some(HashMap::new());
    }
    let output = String::from_utf8_lossy(&output);
    let values = names
        .iter()
        .filter_map(|name| value_of(&output, name).map(|value| (name.clone(), value)));
    Some(values.collect())
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, Read as _};
    use std::os::unix::fs::PermissionsExt as _;

    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    use talia_prims::{ManualClock, SystemClock};

    use super::*;

    #[test]
    fn the_shell_is_read_from_the_password_file() {
        let passwd = "root:x:0:0:root:/root:/bin/bash\nme:x:1000:1000::/home/me:/usr/bin/fish\n";
        assert_eq!(shell_of(passwd, 1000).as_deref(), Some("/usr/bin/fish"));
        assert_eq!(shell_of(passwd, 7), None);
    }

    /// A "shell" that exports what a profile would and runs the command in a
    /// real one, without reading anybody's profile.
    fn shell(folder: &Path, name: &str, body: &str) -> PathBuf {
        let path = folder.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn asked(names: &[&str]) -> Vec<String> {
        names.iter().map(|&name| name.to_owned()).collect()
    }

    #[tokio::test]
    async fn a_real_shell_answers_for_what_it_has() {
        let folder = tempfile::tempdir().unwrap();
        let clock = SystemClock::new();
        for (name, run) in [("bash", "/bin/bash --norc --noprofile"), ("sh", "/bin/sh")] {
            let body = format!(
                "PROFILED='a \"quoted\" value'; export PROFILED\nEMPTY_THERE=; export EMPTY_THERE\nexec {run} -c \"$2\""
            );
            let shell = shell(folder.path(), name, &body);
            let names = asked(&["PROFILED", "EMPTY_THERE", "TALIA_ABSENT", "HOME"]);
            let read = read_variables(&shell, &names, &clock).await;
            assert_eq!(read["PROFILED"], "a \"quoted\" value", "{name}");
            assert_eq!(read["HOME"], std::env::var("HOME").unwrap(), "{name}");
            assert_eq!(read.len(), 2, "{name}");
            // One name a shell cannot be asked for, and nothing is read.
            let names = asked(&["PROFILED", "lower"]);
            assert!(read_variables(&shell, &names, &clock).await.is_empty());
        }
        let failing = shell(folder.path(), "failing", "printf 'x\\n'; exit 3");
        let names = asked(&["HOME"]);
        assert!(read_variables(&failing, &names, &clock).await.is_empty());
        let missing = folder.path().join("no-shell");
        assert!(read_variables(&missing, &names, &clock).await.is_empty());
    }

    #[tokio::test]
    async fn a_shell_that_does_not_answer_is_given_up_on_and_ended() {
        let folder = tempfile::tempdir().unwrap();
        let shell = shell(folder.path(), "bash", "exec /bin/sleep 600");
        let clock = ManualClock::default();
        let waiting = clock.clone();
        let read =
            tokio::spawn(async move { read_variables(&shell, &asked(&["HOME"]), &waiting).await });
        while !read.is_finished() {
            clock.advance(TIMEOUT).await;
        }
        assert!(read.await.unwrap().is_empty());
    }

    /// A server started from a terminal or tmux has a controlling terminal, and
    /// a real interactive shell must answer it all the same. This test runs
    /// itself again as the leader of a session on a terminal of its own.
    #[test]
    fn an_interactive_shell_answers_a_server_that_has_a_terminal() {
        if let Some(answer) = std::env::var_os("TALIA_TEST_ON_A_TERMINAL") {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let names = asked(&["FROM_PROFILE"]);
            let clock = SystemClock::new();
            let read = runtime.block_on(read_variables(Path::new("/bin/sh"), &names, &clock));
            let value = read.get("FROM_PROFILE").map_or("", String::as_str);
            std::fs::write(answer, value).unwrap();
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let profile = "FROM_PROFILE=read; export FROM_PROFILE\n";
        std::fs::write(home.path().join(".profile"), profile).unwrap();
        let answer = home.path().join("answer");
        let terminal = native_pty_system().openpty(PtySize::default()).unwrap();
        let mut again = CommandBuilder::new(std::env::current_exe().unwrap());
        again.args([
            "login_shell::tests::an_interactive_shell_answers_a_server_that_has_a_terminal",
            "--exact",
        ]);
        again.env("HOME", home.path());
        again.env("TALIA_TEST_ON_A_TERMINAL", &answer);
        again.env_remove("ENV");
        let mut child = terminal.slave.spawn_command(again).unwrap();
        drop(terminal.slave);
        let mut output = terminal.master.try_clone_reader().unwrap();
        let mut said = Vec::new();
        // It ends with an error once the last process on the terminal is gone.
        let _ended = output.read_to_end(&mut said);
        let said = String::from_utf8_lossy(&said);
        assert!(child.wait().unwrap().success(), "{said}");
        assert_eq!(std::fs::read_to_string(answer).unwrap(), "read", "{said}");
    }

    #[tokio::test]
    async fn a_lookup_dropped_midway_ends_what_the_profile_started() {
        let folder = tempfile::tempdir().unwrap();
        let fifo = folder.path().join("held");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.unwrap().success());
        // Both sleeps hold the fifo open for writing until they are killed.
        let body = format!(
            "exec 3>'{}'; /bin/sleep 600 & echo started >&3; exec /bin/sleep 600",
            fifo.display()
        );
        let shell = shell(folder.path(), "bash", &body);
        let clock = ManualClock::default();
        let read =
            tokio::spawn(async move { read_variables(&shell, &asked(&["HOME"]), &clock).await });
        let held = tokio::task::spawn_blocking(move || {
            let mut held = std::io::BufReader::new(std::fs::File::open(fifo).unwrap());
            let mut line = String::new();
            held.read_line(&mut line).unwrap();
            held
        });
        let mut held = held.await.unwrap();
        read.abort();
        assert!(read.await.unwrap_err().is_cancelled());
        // A thread of its own, not one the runtime waits for when a run fails.
        let (ended, end) = std::sync::mpsc::channel();
        std::thread::spawn(move || ended.send(held.read_to_end(&mut Vec::new())));
        // Only a run that fails waits this long.
        let end = end.recv_timeout(Duration::from_secs(20));
        end.expect("a process of the profile is still running")
            .unwrap();
    }

    #[test]
    fn a_value_is_what_stands_between_the_marks() {
        let (start, end) = (start("A"), end("A"));
        let value = |middle: &str| value_of(&format!("noise\n{start}\n{middle}{end}\n"), "A");
        assert_eq!(value("one\n").as_deref(), Some("one"));
        assert_eq!(value("one\ntwo\n").as_deref(), Some("one\ntwo"));
        assert_eq!(value("").as_deref(), None);
        let inside = format!("x{end}y\n");
        assert_eq!(value(&inside).as_deref(), Some(inside.trim_end()));
        assert_eq!(value_of("", "A"), None);
    }
}
