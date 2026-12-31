//! SECURITY: the server's program that lies beside the app and goes with it. A Mac's bundle holds
//! both and is swapped as one. On Linux they are two files in a folder that may hold anything of the
//! person's, so they are swapped one after the other ([`super::swap`]): the server first and the app
//! last, and back the other way round. The app decides which version there is, and its server follows.
//!
//! What was in the middle of that when it was cut off is told by the digests of the two servers, which
//! are written down before the first step: never by a guess at how far it came.
//!
//! Only a server that is the app's own is taken along ([`server`]). An app that has none gets none.

use std::fs::File;
use std::io::{self, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::swap::{World, answers};
use super::{Failure, Package, unpack};

const ELF: &[u8] = b"\x7fELF";
/// How a script begins that stands for the server in a test.
#[cfg(any(test, feature = "testing"))]
pub const STAND_IN: &[u8] = b"#!/bin/sh\n# talia's server, in a test\n";

/// The server beside `app` that goes with it. None for what only has the name:
///
/// - a link, such as the terminal's command in `~/.local/bin`: it leads to another installation;
/// - a script, such as the launcher that `talia install` writes;
/// - the program of a server's own download, known by the web app in its folder. That one has
///   `talia update`.
///
/// # Errors
/// When what lies there cannot be read: then nobody knows whose it is.
pub(super) fn server(package: Package, app: &Path) -> io::Result<Option<PathBuf>> {
    let own = |server: &PathBuf| !server.with_file_name("web").join("index.html").exists();
    let Some(server) = place(package, app).filter(own) else {
        return Ok(None);
    };
    Ok(is_program(&server)?.then_some(server))
}

/// Where it would be.
fn place(package: Package, app: &Path) -> Option<PathBuf> {
    let is_one = !package.beside.is_empty() && app.file_name()? != package.beside;
    is_one.then(|| app.with_file_name(package.beside))
}

fn is_program(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(about) if about.is_file() => {}
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    }
    let mut head = Vec::new();
    File::open(path)?.take(64).read_to_end(&mut head)?;
    #[cfg(any(test, feature = "testing"))]
    if head.starts_with(STAND_IN) {
        return Ok(true);
    }
    Ok(head.starts_with(ELF))
}

/// The state that the data have with this server. None when it does not run here or is none.
pub(super) fn last_migration(server: &Path) -> Option<i64> {
    let (said, _) = answers(server, &["service", "last-migration"])?;
    said.trim().parse().ok()
}

/// Which of two versions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Which {
    Before,
    New,
}

/// The digests of the two servers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Sums {
    from: String,
    to: String,
}

impl Sums {
    fn of(&self, which: Which) -> &str {
        match which {
            Which::Before => &self.from,
            Which::New => &self.to,
        }
    }

    /// Which of the two `path` is. None: neither, or nothing is there.
    fn which(&self, path: &Path) -> io::Result<Option<Which>> {
        match std::fs::symlink_metadata(path) {
            Ok(about) if about.is_file() => {}
            Ok(_) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        let sum = sum(path)?;
        let all = [Which::Before, Which::New];
        Ok(all.into_iter().find(|which| self.of(*which) == sum))
    }
}

fn sum(path: &Path) -> io::Result<String> {
    unpack::sum(&mut File::open(path)?).map(|sum| unpack::to_hex(&sum))
}

/// The server beside the app, and the one in the update's folder.
#[derive(Debug)]
pub(super) struct Pair {
    pub installed: PathBuf,
    pub staged: PathBuf,
}

impl Pair {
    /// Where the two are; whether they are there is not asked. None where the server is no file of
    /// its own.
    pub fn of(package: Package, app: &Path, staged: &Path) -> Option<Self> {
        Some(Self {
            installed: place(package, app)?,
            staged: place(package, staged)?,
        })
    }

    /// Whether the one that was fetched may take the place of the other. Runs both: only after all
    /// else was looked at.
    pub fn check(&self, version: &str) -> Result<(), Failure> {
        let about = std::fs::symlink_metadata(&self.installed);
        let ours = rustix::process::geteuid().as_raw();
        if !about.is_ok_and(|about| about.uid() == ours) {
            return Err(Failure::Place(
                "the server beside it belongs to another user",
            ));
        }
        if !is_program(&self.staged).unwrap_or(false) {
            let why = "it holds no server, and this app has one beside it";
            return Err(Failure::Archive(why.to_owned()));
        }
        let Some(new) = last_migration(&self.staged) else {
            return Err(Failure::DoesNotStart(version.to_owned()));
        };
        match last_migration(&self.installed) {
            // It may be anybody's program.
            None => Err(Failure::Place(
                "the program `talia` beside it does not answer as talia's server",
            )),
            Some(now) if now > new => Err(Failure::OlderServer(version.to_owned())),
            Some(_) => Ok(()),
        }
    }

    pub fn sums(&self) -> io::Result<Sums> {
        Ok(Sums {
            from: sum(&self.installed)?,
            to: sum(&self.staged)?,
        })
    }

    /// Whether the server beside the app is not the one of the other version. What is neither of the
    /// two was put there, or taken away, by the person since.
    pub fn is_whole(&self, sums: &Sums, wanted: Which) -> bool {
        // The same in both versions: it cannot be the wrong one.
        sums.from == sums.to || { sums.which(&self.installed) }
            .is_ok_and(|here| here.is_none_or(|it| it == wanted))
    }

    /// The same, after it was put there if it was not. The one that lies there is not taken from
    /// under somebody's server: then a later start does it.
    pub fn follow(&self, sums: &Sums, wanted: Which, world: &dyn World) -> bool {
        self.is_whole(sums, wanted)
            || matches!(sums.which(&self.staged), Ok(Some(there)) if there == wanted)
                && matches!(sums.which(&self.installed), Ok(Some(_)))
                && !world.is_somebodys(&self.installed)
                && world.exchange(&self.staged, &self.installed).is_ok()
    }
}

/// The first words with which `talia` is no server: its commands for a terminal, and the helpers that
/// a server or an agent starts, which end with those. Every other word is a folder that it is to
/// serve. A test compares this with the server's own code.
const COMMANDS: [&str; 31] = [
    // talia_cli's.
    "app",
    "auth",
    "browser",
    "doctor",
    "environment",
    "feedback",
    "mcp",
    "pair",
    "project",
    "report",
    "theme",
    "thread",
    "trace",
    "triage",
    "usage",
    "workflow",
    // talia_server::options.
    "connect",
    "import",
    "install",
    "methods",
    "service",
    "status",
    "tunnel",
    "uninstall",
    "up",
    "update",
    // The helpers.
    "__document-text",
    "__managed-chatgpt-token",
    "__draw-page",
    "acp-mcp-bridge",
    "acp-mcp-call",
];

/// Whether a server runs from the file `program`, but for the process `ours`. One that lost its file
/// would not find itself any more when it starts its helpers. A command of the terminal is over
/// soon and does not count.
pub(super) fn is_served(program: &Path, ours: Option<u32>) -> bool {
    let (Ok(program), Ok(processes)) = (std::fs::metadata(program), std::fs::read_dir("/proc"))
    else {
        return false;
    };
    processes.flatten().any(|process| {
        let name = process.file_name();
        let Some(id) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
            return false;
        };
        // Another user's cannot be seen, and are not this user's to look after.
        let runs = std::fs::metadata(process.path().join("exe"));
        let is_it =
            runs.is_ok_and(|runs| (runs.dev(), runs.ino()) == (program.dev(), program.ino()));
        is_it && Some(id) != ours && serves(&process.path().join("cmdline"))
    })
}

/// By what the process was given: `talia [start|serve] [options] [folder]`. For a moment after its start
/// the system names a process's file and not yet its words. Then it counts as a server: nobody can say
/// that it is none, and its file stays.
fn serves(given: &Path) -> bool {
    let given = std::fs::read(given).unwrap_or_default();
    let first = given.split(|byte| *byte == 0).nth(1).unwrap_or_default();
    !COMMANDS.iter().any(|command| command.as_bytes() == first)
}

#[cfg(test)]
mod tests;
