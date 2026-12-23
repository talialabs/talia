//! `branch.<name>.talia-private = owner/name.private`: a branch with this note
//! holds commits of a private repository, also where no remote of it is left.
//! The note goes along to what talia makes from such a branch. Upstream has
//! none.

use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, Result};
use crate::text::ascii_trim;

use super::private::{Ways, private_repository, remotes};

const OPERATION: &str = "GitVcsDriver.privateNote";
/// GitHub's longest owner and name are 139 bytes together.
const MAX_NAME_BYTES: usize = 200;

fn key(branch: &str) -> String {
    format!("branch.{branch}.talia-private")
}

/// Whether `name` is what a note says, `owner/name.private`, in characters
/// that are harmless in a setting and in a ref.
#[must_use]
pub fn is_private_name(name: &str) -> bool {
    let plain = |part: &str| {
        let odd = |c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.');
        !part.starts_with(['.', '-']) && !part.contains("..") && !part.contains(odd)
    };
    name.len() <= MAX_NAME_BYTES
        && name.split_once('/').is_some_and(|(owner, repository)| {
            let named = repository.strip_suffix(".private");
            !owner.is_empty()
                && !owner.ends_with(".lock")
                && plain(owner)
                && plain(repository)
                && named.is_some_and(|named| !named.is_empty())
        })
}

impl GitDriver {
    /// The note of the local branch that `start` is, if it is one and has one.
    /// Where git cannot tell, there is none: in a repository without notes no
    /// branch may fail for this.
    pub(crate) async fn note_of_start(&self, cwd: &Path, start: &str) -> Result<Option<String>> {
        let read = async {
            let wanted = r"^branch\..*\.talia-private$";
            let args = ["config", "-z", "--get-regexp", wanted];
            let exec = Exec::new(OPERATION, cwd, args).allow_failure();
            let listing = self.stdout(exec).await?;
            if listing.is_empty() {
                return Ok(None);
            }
            let args = [
                "rev-parse",
                "--symbolic-full-name",
                "--verify",
                "--quiet",
                "--end-of-options",
                start,
            ];
            let exec = Exec::new(OPERATION, cwd, args).allow_failure();
            let full = self.stdout(exec).await?;
            let branch = ascii_trim(&full).strip_prefix("refs/heads/");
            let wanted = branch.map(key);
            let mut records = listing.split('\0').filter_map(|it| it.split_once('\n'));
            let note = records.find(|(key, _)| wanted.as_deref() == Some(*key));
            Ok::<_, Error>(note.map(|(_, note)| note.to_owned()))
        };
        match read.await {
            Err(Error::Cancelled) => Err(Error::Cancelled),
            Err(error) => {
                tracing::warn!(%error, "could not read whether a branch is private");
                Ok(None)
            }
            found => found,
        }
    }

    /// Notes that `branch` holds commits of `repository`.
    ///
    /// # Errors
    ///
    /// When git cannot write the setting.
    pub async fn write_private_note(
        &self,
        cwd: &Path,
        branch: &str,
        repository: &str,
    ) -> Result<()> {
        self.write_config(cwd, &key(branch), repository).await
    }

    /// Gives the branch just made the note of what it was made from. A branch
    /// that cannot have it goes again: git could publish it.
    pub(crate) async fn keep_note(&self, cwd: &Path, branch: &str, note: &str) -> Result<()> {
        // A cancel must not leave the branch without its note.
        let kept = self.with_cancel(CancellationToken::new());
        let written = kept.write_private_note(cwd, branch, note).await;
        if written.is_err()
            && let Err(error) = kept.delete_local_branch(cwd, branch, true).await
        {
            tracing::warn!(%error, "could not remove a private branch that has no note");
        }
        written
    }

    /// The private repository whose commits the first of `branches` that says
    /// so holds: by its note, or because it follows, or its `pushRemote`
    /// names, a remote with a private address.
    ///
    /// # Errors
    ///
    /// When git cannot tell.
    pub async fn private_repository_of(
        &self,
        cwd: &Path,
        branches: &[&str],
    ) -> Result<Option<String>> {
        let exec = Exec::new(OPERATION, cwd, ["remote", "-v"]);
        let listed = self.stdout(exec).await?;
        let mut remotes = remotes(&listed);
        let args = ["config", "-z", "--get-regexp", Ways::WANTED];
        let exec = Exec::new(OPERATION, cwd, args).allow_failure();
        let settings = self.stdout(exec).await?;
        let ways = Ways::read(&settings, &mut remotes);
        if let Some(note) = branches.iter().find_map(|branch| ways.noted.get(branch)) {
            return Ok(Some(note.clone()));
        }
        let goes = branches.iter().flat_map(|branch| {
            let set = [ways.pushed.get(branch), ways.followed.get(branch)];
            set.into_iter().flatten().copied()
        });
        // `.` follows a local branch.
        let mut goes = goes.filter(|goes| *goes != ".");
        Ok(goes.find_map(|goes| match remotes.get(goes) {
            Some(remote) => remote.private(),
            // An address instead of a name.
            None => private_repository(goes),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::is_private_name;

    #[test]
    fn only_a_private_repository_in_plain_characters_is_a_note() {
        for name in ["acme/app.private", "a-b_c.d/E.f.private"] {
            assert!(is_private_name(name), "{name}");
        }
        for name in [
            "",
            "app.private",
            "acme/app",
            "acme/.private",
            "/app.private",
            "acme/a/app.private",
            "-acme/app.private",
            "acme.lock/app.private",
            "ac me/app.private",
            "acme/a..b.private",
            "acme/app.private\n",
        ] {
            assert!(!is_private_name(name), "{name}");
        }
        let long = format!("acme/{}.private", "a".repeat(200));
        assert!(!is_private_name(&long));
    }
}
