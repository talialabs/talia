//! SECURITY: everything that runs or writes code is in this file.
//!
//! A workflow definition is a program. The server runs it with the rights of
//! its own user, outside any agent's permissions: it may start any command.
//! What runs is only the files of the workflows folder, which whoever can write
//! there controls: the user, and a client with `terminal:operate` through
//! `workflows.saveDefinition`. Nothing runs while the `workflowsEnabled`
//! setting is off. The process is `node` running `host/host.mjs`.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use rustix::process::{Pid, Signal, getpgid, kill_process_group};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use tokio::process::{Child, Command};

/// The oldest Node that runs a `.ts` file as it is.
pub(crate) const NODE_NEEDED: &str = "Node.js 22.18 or newer";

/// The variable the host and all it starts carry, and the file that says which
/// process group was last started with which value of it.
const MARK: &str = "TALIA_WORKFLOW_HOST";
const RECORD: &str = "group";

/// The host's two files, built into the server.
const HOST: &str = include_str!("../host/host.mjs");
const VENDOR: &str = include_str!("../host/vendor.mjs");

/// Why the program cannot run definitions.
#[derive(Debug)]
pub(crate) enum Unfit {
    /// It did not start, or does not answer as Node.js does.
    Absent(io::Error),
    /// A Node.js of this version, which does not run a `.ts` file.
    Old(String),
}

/// Which program runs definitions, and where the host's own files are put.
#[derive(Clone, Debug)]
pub(crate) struct Exec {
    node: OsString,
    host_dir: PathBuf,
}

impl Exec {
    /// `node` is the program to start; the host's files go in
    /// `<state_dir>/workflow-host`.
    pub(crate) fn new(node: Option<OsString>, state_dir: &Path) -> Self {
        Self {
            node: node.unwrap_or_else(|| "node".into()),
            host_dir: state_dir.join("workflow-host"),
        }
    }

    /// Fails when the program is not a Node.js that runs a `.ts` file as it is.
    pub(crate) async fn check(&self) -> Result<(), Unfit> {
        let output = Command::new(&self.node)
            .args([
                "-p",
                "process.versions.node + ' ' + !!process.features.typescript",
            ])
            .env_remove("TALIA_TEST_SESSION")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(Unfit::Absent)?;
        let said = String::from_utf8_lossy(&output.stdout);
        match said.trim().split_once(' ') {
            Some((_, "true")) if output.status.success() => Ok(()),
            Some((version, "false")) if output.status.success() => {
                Err(Unfit::Old(version.to_owned()))
            }
            _ => Err(Unfit::Absent(io::Error::other(
                "it does not answer as Node.js does",
            ))),
        }
    }

    /// Starts the host, which answers on lines that begin with `marker`. It and
    /// whatever it starts are one process group, marked with `mark`, and it
    /// ends with its requests.
    ///
    /// The requests are written to the child's stdin, which a shell moves to
    /// descriptor 3 before it becomes `node`: a program that a step starts with
    /// `stdio: "inherit"` would read them otherwise.
    pub(crate) fn start(&self, marker: &str, mark: &str) -> io::Result<Child> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.host_dir)?;
        put(&self.host_dir.join("vendor.mjs"), VENDOR)?;
        let host = self.host_dir.join("host.mjs");
        put(&host, HOST)?;
        let child = Command::new("/bin/sh")
            .args(["-c", r#"exec "$0" "$1" "$2" 3<&0 </dev/null"#])
            .arg(&self.node)
            .arg(&host)
            .arg(marker)
            .env(MARK, mark)
            // The test sign-in is the one thing of the server's environment
            // that a workflow has no business with.
            .env_remove("TALIA_TEST_SESSION")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()?;
        talia_prims::descriptors::give_back(child.id());
        if let Some(group) = child.id() {
            put(&self.host_dir.join(RECORD), &format!("{group} {mark}"))?;
        }
        Ok(child)
    }

    /// Ends what is left of a host whose server died: it may still be inside a
    /// step that does not return, which would then run beside its own second
    /// try. A group id may be another's by now, so the group is ended only when
    /// a process of it carries the mark it was started with.
    pub(crate) fn end_left(&self) {
        let Ok(record) = std::fs::read_to_string(self.host_dir.join(RECORD)) else {
            return;
        };
        let Some((group, mark)) = record.split_once(' ') else {
            return;
        };
        let Some(group) = group.parse().ok().and_then(Pid::from_raw) else {
            return;
        };
        if marked(group, mark)
            && let Err(error) = kill_process_group(group, Signal::KILL)
        {
            tracing::warn!(%error, "an old workflow host could not be ended");
        }
    }

    /// The program's name, for a message.
    pub(crate) fn program(&self) -> String {
        self.node.to_string_lossy().into_owned()
    }
}

/// Whether a process of `group` was started with `mark`.
fn marked(group: Pid, mark: &str) -> bool {
    let wanted = format!("{MARK}={mark}");
    match cfg!(target_os = "macos") {
        true => marked_without_proc(group, &wanted),
        false => marked_in_proc(group, &wanted),
    }
}

/// As a Mac is asked, which has no `/proc`: through `sysinfo`, as for the
/// process diagnostics there. A Mac keeps the environment of its own programs
/// to itself, so the mark is found on `node` and what else is installed.
pub(crate) fn marked_without_proc(group: Pid, wanted: &str) -> bool {
    let mut system = System::new();
    let environments = ProcessRefreshKind::nothing()
        .with_environ(UpdateKind::Always)
        .without_tasks();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, environments);
    system.processes().iter().any(|(pid, process)| {
        let carries = process
            .environ()
            .iter()
            .any(|line| line == OsStr::new(wanted));
        let pid = i32::try_from(pid.as_u32()).ok().and_then(Pid::from_raw);
        carries && pid.and_then(|pid| getpgid(Some(pid)).ok()) == Some(group)
    })
}

fn marked_in_proc(group: Pid, wanted: &str) -> bool {
    let wanted = wanted.as_bytes();
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return false;
    };
    processes.flatten().any(|entry| {
        group_of(&entry.path()) == Some(group.as_raw_nonzero().get())
            && std::fs::read(entry.path().join("environ"))
                .is_ok_and(|held| held.split(|byte| *byte == 0).any(|line| line == wanted))
    })
}

/// The process group a `/proc` entry says it is of. `getpgid` cannot be asked:
/// a kernel thread's group is 0, which it takes for impossible.
fn group_of(process: &Path) -> Option<i32> {
    let stat = std::fs::read_to_string(process.join("stat")).ok()?;
    // The name, in brackets, may itself have spaces and brackets.
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_ascii_whitespace().nth(2)?.parse().ok()
}

/// Writes one of the host's own files, readable by this user only.
fn put(path: &Path, text: &str) -> io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|held| held == text) {
        return Ok(());
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    io::Write::write_all(&mut file, text.as_bytes())
}

/// What a definition file may be called: one name, never a path.
pub(crate) fn is_definition_name(name: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let Some((stem, extension)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(extension, "ts" | "mts" | "js" | "mjs")
        && stem.bytes().next().is_some_and(word)
        && stem
            .bytes()
            .all(|byte| word(byte) || byte == b'.' || byte == b'-')
}

/// The folder of definition files, or one file of it.
#[derive(Clone, Debug)]
pub(crate) struct Folder {
    pub(crate) directory: PathBuf,
    /// The one file, when the server was pointed at one.
    pub(crate) single: Option<String>,
}

impl Folder {
    /// `target` is a folder, or a file when it is named like a definition.
    pub(crate) fn new(target: &Path) -> Self {
        let name = target.file_name().and_then(|name| name.to_str());
        match (name, target.parent()) {
            (Some(name), Some(parent)) if is_definition_name(name) => Self {
                directory: parent.to_owned(),
                single: Some(name.to_owned()),
            },
            _ => Self {
                directory: target.to_owned(),
                single: None,
            },
        }
    }

    pub(crate) fn make(&self) -> io::Result<()> {
        std::fs::create_dir_all(&self.directory)
    }

    /// Every name in the folder, or the one file, in the order JavaScript sorts
    /// strings. A folder that is not there is empty.
    pub(crate) fn entries(&self) -> io::Result<Vec<String>> {
        if let Some(single) = &self.single {
            return Ok(if self.directory.join(single).try_exists()? {
                vec![single.clone()]
            } else {
                Vec::new()
            });
        }
        let listed = match std::fs::read_dir(&self.directory) {
            Ok(listed) => listed,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut names = Vec::new();
        for entry in listed {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        Ok(names)
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.directory.join(name)
    }

    pub(crate) fn read(&self, name: &str) -> Option<String> {
        let bytes = std::fs::read(self.path(name)).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Where `source` is tried before it becomes `name`: beside it, so that
    /// what it imports resolves the same way, and hidden by its dot.
    pub(crate) fn draft(&self, name: &str, number: u64) -> PathBuf {
        let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
        self.directory
            .join(format!(".{name}.check-{number}.{extension}"))
    }

    pub(crate) fn write(path: &Path, source: &str) -> io::Result<()> {
        std::fs::write(path, source)
    }

    pub(crate) fn delete(path: &Path) -> io::Result<()> {
        std::fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_file_of_the_folder() {
        for name in ["release.ts", "a.b-c_1.mjs", "_x.js", "9.mts"] {
            assert!(is_definition_name(name), "{name}");
        }
        for name in [
            "../x.ts",
            "a/b.ts",
            ".draft.ts",
            "-x.ts",
            "x.tsx",
            "x.json",
            "x",
            ".ts",
            "é.ts",
            "a b.ts",
        ] {
            assert!(!is_definition_name(name), "{name}");
        }
    }
}
