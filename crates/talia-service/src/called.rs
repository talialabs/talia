//! How the commands that a text names are called on this machine: `talia …` when
//! that starts this talia in a terminal, else with the program's full path, and
//! with `--base-dir` when the data is not in the usual folder. Upstream:
//! `cli/invocation.ts` (`resolveHostCliHint`).

use std::borrow::Cow;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::command::{APPS, finds};
use crate::{APP, folder_option, shown};

/// The start of a command in a text, which then goes on to the next `` ` ``.
const NAMED: &str = "`talia ";

#[derive(Clone, Debug)]
pub struct Called {
    program: String,
    /// The option with the data folder, unless it is the usual one.
    folder: String,
}

/// The program to name for `program`, which is this process's file with its links
/// resolved. An installed one is named by the link that updates move.
fn own(home: &Path, program: Option<&Path>) -> PathBuf {
    let installed = home.join(APP).join("talia");
    let Some(program) = program else {
        return installed;
    };
    let is_installed = installed.canonicalize().is_ok_and(|real| {
        let apps = home.join(APPS).canonicalize();
        real == program || apps.is_ok_and(|apps| program.starts_with(apps))
    });
    match is_installed {
        true => installed,
        false => program.to_owned(),
    }
}

/// How `program` is called where `path` is the `PATH`.
fn short(home: &Path, path: &OsStr, program: &Path) -> String {
    match finds(path, program) {
        true => "talia".to_owned(),
        false => shown(home, program),
    }
}

/// The installed talia as it is called where `path` is the `PATH`; without one,
/// `program`, which is this process's file.
pub(crate) fn installed_or(home: &Path, path: &OsStr, program: Option<&Path>) -> String {
    let installed = home.join(APP).join("talia");
    match installed.is_file() {
        true => short(home, path, &installed),
        false => short(home, path, &own(home, program)),
    }
}

/// Whether the command of `words` takes `--base-dir`. There is one service for
/// each user, which knows its folder.
fn takes_folder(words: &str) -> bool {
    let mut words = words.split_whitespace();
    match words.next() {
        Some("service") => words.next() == Some("install"),
        Some("install" | "uninstall" | "import" | "methods" | "app" | "browser") | None => false,
        Some(word) => !word.starts_with('-'),
    }
}

impl Called {
    /// `path` is the `PATH` of the terminal, and `base_dir` where the data is.
    #[must_use]
    pub fn new(home: &Path, path: &OsStr, program: Option<&Path>, base_dir: &Path) -> Self {
        Self {
            program: short(home, path, &own(home, program)),
            folder: folder_option(home, base_dir),
        }
    }

    /// The command of `words`, such as `connect status`.
    #[must_use]
    pub fn command(&self, words: &str) -> String {
        let names_one = words.contains("--base-dir");
        let folder = (!names_one && takes_folder(words)).then_some(self.folder.as_str());
        format!("{} {words}{}", self.program, folder.unwrap_or_default())
    }

    /// `text` with every `` `talia …` `` in it as it is called here.
    #[must_use]
    pub fn put(&self, text: &str) -> String {
        self.each(text, |command| Cow::Borrowed(command))
    }

    /// The same for a text that is JSON.
    #[must_use]
    pub fn put_json(&self, text: &str) -> String {
        self.each(text, |command| {
            let quoted = serde_json::Value::from(command).to_string();
            Cow::Owned(quoted[1..quoted.len() - 1].to_owned())
        })
    }

    fn each(&self, text: &str, write: impl Fn(&str) -> Cow<'_, str>) -> String {
        let mut done = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, named)) = rest.split_once(NAMED) {
            let Some((words, after)) = named.split_once('`') else {
                break;
            };
            done.push_str(before);
            done.push('`');
            done.push_str(&write(&self.command(words)));
            done.push('`');
            rest = after;
        }
        done + rest
    }
}
