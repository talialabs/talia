//! Committing and pushing as the git panel's actions do it
//! (`prepareCommitContext`, `commit` and `pushCurrentBranch` of
//! `GitVcsDriverCore.ts`).

mod branch;
mod commit;
pub(crate) mod context;
pub(crate) mod hooks;
mod index;
mod note;
mod private;
mod push;
mod stage;
mod watch;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::driver::GitDriver;
use crate::error::GitCommandError;

pub use branch::{ChangeRequestBase, Published, RangeContext};
pub use commit::{CommitOptions, Committed, Stage};
pub use context::CommitContext;
pub(crate) use hooks::Approval;
pub use hooks::{PushHooks, Refusal};
pub use note::is_private_name;
pub(crate) use push::publish_name;
pub use push::{PushTarget, Pushed, PushedStatus};
pub use watch::{GitProgress, ProgressSink};

/// A folder of our own that goes when it is dropped.
#[derive(Debug)]
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            tracing::debug!(%error, "could not remove a scratch folder");
        }
    }
}

impl GitDriver {
    fn scratch_in(&self, parent: &Path, name: &str) -> io::Result<Scratch> {
        let folder = parent.join(format!(
            "talia-{name}-{}-{}",
            std::process::id(),
            self.ids.v4()
        ));
        scratch(folder)
    }

    fn temp_folder(&self) -> PathBuf {
        let base = self.vcs.settings.env.get(std::ffi::OsStr::new("TMPDIR"));
        base.map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
    }
}

/// Makes `folder`, which is removed again when the answer is dropped.
pub(crate) fn scratch(folder: PathBuf) -> io::Result<Scratch> {
    fs::DirBuilder::new().create(&folder)?;
    Ok(Scratch(folder))
}

/// An error raised here, about a `git <command>` that did not run or whose
/// surroundings failed.
fn refusal(
    operation: &'static str,
    command: &'static str,
    cwd: &Path,
    detail: impl Into<String>,
) -> GitCommandError {
    GitCommandError::new(operation, command, cwd, detail)
}
