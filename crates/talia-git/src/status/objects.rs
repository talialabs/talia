//! The object folder of a background fetch (`fetchRemoteForStatus`). A fetch
//! that fails or is killed leaves its partial `tmp_pack_*` behind, and nothing
//! tells it apart from that of another git. So the download goes into a folder
//! that only this fetch writes to, what is complete there is taken over, and the
//! folder is removed. No ref may point at an object the repository does not have
//! yet.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::fetch::FETCH_TIMEOUT;
use super::remote::git_dir_args;
use crate::actions::context::quoted;
use crate::actions::hooks::write_script;
use crate::actions::{Scratch, scratch};
use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::{Error, GitCommandError, Result};
use crate::process::Env;

const OPERATION: &str = "GitVcsDriver.fetchRemoteForStatus";

/// How long the hook may take to start. Not a length that anything is polled at:
/// a test's clock knows those sleeps by their length, and fetches run beside them.
const START_LIMIT: Duration = Duration::from_millis(10_100);

/// What one fetch runs with.
struct Fetch<'a> {
    cwd: &'a Path,
    common_dir: &'a Path,
    remote: &'a str,
    env: &'a Env,
}

impl Fetch<'_> {
    /// `git <options> fetch <mode> ...`, which downloads into `objects`.
    fn exec<'a>(
        &'a self,
        options: &[&str],
        mode: &str,
        objects: &Path,
        alternates: &OsStr,
    ) -> Exec<'a> {
        let mut args = git_dir_args(Some(self.common_dir));
        args.extend(options.iter().map(OsString::from));
        args.extend(
            [
                "fetch",
                mode,
                "--no-tags",
                // Written without a lock: overlapping a `git pull` fails it.
                "--no-write-fetch-head",
                "--",
                self.remote,
            ]
            .map(OsString::from),
        );
        let own = Env::from([
            ("GIT_OBJECT_DIRECTORY".into(), objects.into()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES".into(), alternates.into()),
        ]);
        Exec::new(OPERATION, self.cwd, args)
            .env(self.env)
            .env(&own)
            .timeout(FETCH_TIMEOUT)
            .fallback("Background Git fetch exited with a non-zero status.")
    }
}

impl GitDriver {
    /// Fetches `remote` by way of an object folder of its own. `self` runs no
    /// hook of the repository.
    pub(super) async fn fetch_apart(
        &self,
        cwd: &Path,
        common_dir: &Path,
        remote: &str,
        env: &Env,
    ) -> Result<()> {
        let objects = common_dir.join("objects");
        // Named so that `git gc` prunes one that a crash left.
        let name = format!("tmp_objdir-talia-{}-{}", std::process::id(), self.ids.v4());
        let private = scratch(objects.join(name)).map_err(|error| unusable(cwd, &error))?;
        let fetch = Fetch {
            cwd,
            common_dir,
            remote,
            env,
        };
        let fetched = self.fetch_through(&fetch, &objects, private.path()).await;
        remove(private).await;
        fetched
    }

    async fn fetch_through(&self, fetch: &Fetch<'_>, objects: &Path, private: &Path) -> Result<()> {
        let cwd = fetch.cwd;
        // Only this file can start a chain of alternates (inherited ones are
        // not passed on), and git has to follow it anew each time.
        let chained = objects.join("info/alternates");
        let chained = tokio::fs::try_exists(chained).await.unwrap_or(true);
        let counted = if chained {
            let mut args = git_dir_args(Some(fetch.common_dir));
            args.extend(["count-objects", "-v"].map(OsString::from));
            let exec = Exec::new("GitVcsDriver.fetchRemoteForStatus.alternates", cwd, args);
            self.stdout(exec).await?
        } else {
            String::new()
        };
        let repository = objects.to_string_lossy();
        let others = counted
            .split('\n')
            .filter_map(|line| line.strip_prefix("alternate: "));
        let alternates: Vec<String> = std::iter::once(repository.as_ref())
            .chain(others)
            .map(quoted)
            .collect();
        let alternates = OsString::from(alternates.join(":"));

        // One fetch both downloads and moves the refs, so a remote that moves on
        // in between cannot fail it. Its `reference-transaction` hook takes the
        // download over once git has locked the refs and before it moves them.
        if let Some(hooks) = self.adopting_hook(cwd, objects, private).await? {
            let mut git = self.clone();
            git.vcs = git.vcs.with_hooks_path(hooks.as_os_str());
            let exec = fetch.exec(&[], "--quiet", private, &alternates);
            let fetched = git.run_git(exec).await;
            // What a failed fetch had finished need not be downloaded again.
            if let Err(error) = adopt(private, objects).await {
                tracing::warn!(%error, "could not take over a background fetch's objects");
            }
            return fetched.map(|_| ());
        }

        let exec = fetch.exec(&[], "--dry-run", private, &alternates);
        let downloaded = self.run_git(exec).await?;
        adopt(private, objects)
            .await
            .map_err(|error| unusable(cwd, &error))?;
        // A dry run names each ref it would move, and is silent when none would.
        if downloaded.stderr.trim().is_empty() {
            return Ok(());
        }
        // This fetch may only move refs to objects the repository has now. If
        // the remote moved on since, it would download: so `pack` is a file in
        // its object folder and every transfer a pack. It then fails, moves
        // nothing, and the next one downloads.
        let sealed = private.join("sealed");
        let seal = async {
            tokio::fs::create_dir(&sealed).await?;
            tokio::fs::write(sealed.join("pack"), "").await
        };
        seal.await.map_err(|error| unusable(cwd, &error))?;
        let exec = fetch.exec(
            &["-c", "fetch.unpackLimit=1"],
            "--quiet",
            &sealed,
            &alternates,
        );
        self.run_git(exec).await.map(|_| ())
    }

    /// The folder with the hook that takes a download over, if git runs one
    /// (2.28 on).
    async fn adopting_hook(
        &self,
        cwd: &Path,
        objects: &Path,
        private: &Path,
    ) -> Result<Option<PathBuf>> {
        if !self.git_at_least(cwd, 28).await? {
            return Ok(None);
        }
        let hooks = private.join("hooks");
        let written = std::fs::create_dir(&hooks).and_then(|()| {
            write_script(
                &hooks.join("reference-transaction"),
                &hook(objects, private),
            )
        });
        if written.is_err() {
            return Ok(None);
        }
        // Git passes over a hook it may not execute (a `noexec` mount) and
        // moves the refs all the same.
        Ok(self.starts(&hooks, START_LIMIT).await.ok().map(|()| hooks))
    }
}

fn hook(objects: &Path, private: &Path) -> String {
    let shell = |path: &Path| format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"));
    let (target, private) = (shell(objects), shell(private));
    [
        "#!/bin/sh".to_owned(),
        "test \"$1\" = prepared || exit 0".to_owned(),
        "cat >/dev/null".to_owned(),
        format!("cd {private} || exit 1"),
        // A pack's index goes last: git reads a pack as soon as it sees it.
        "for f in pack/pack-*.pack pack/pack-*.rev pack/pack-*.promisor [0-9a-f][0-9a-f]/* pack/pack-*.idx; do".to_owned(),
        "  test -f \"$f\" || continue".to_owned(),
        format!("  test -e {target}/\"$f\" && continue"),
        format!("  t={target}/\"${{f%/*}}/tmp_talia_${{f##*/}}\""),
        format!("  mkdir -p {target}/\"${{f%/*}}\" || exit 1"),
        format!(
            "  ln \"$f\" {target}/\"$f\" 2>/dev/null || {{ cp \"$f\" \"$t\" && mv \"$t\" {target}/\"$f\"; }} || exit 1"
        ),
        "done".to_owned(),
        String::new(),
    ]
    .join("\n")
}

/// Moves finished packs and loose objects into the repository, as git's own
/// quarantine does.
async fn adopt(private: &Path, objects: &Path) -> io::Result<()> {
    let (private, objects) = (private.to_owned(), objects.to_owned());
    let moved = tokio::task::spawn_blocking(move || adopt_blocking(&private, &objects));
    moved.await.map_err(io::Error::other)?
}

fn adopt_blocking(private: &Path, objects: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(private)? {
        let folder = entry?.file_name();
        let loose = |name: &str| {
            name.len() == 2 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        };
        if !folder
            .to_str()
            .is_some_and(|name| name == "pack" || loose(name))
        {
            continue;
        }
        let mut names = Vec::new();
        for entry in std::fs::read_dir(private.join(&folder))? {
            let name = entry?.file_name();
            let text = name.to_string_lossy();
            // A `.keep` is that of a fetch still at work: left behind, it would
            // keep its pack out of every repack.
            if !text.starts_with("tmp_") && !text.ends_with(".keep") {
                names.push(name);
            }
        }
        if names.is_empty() {
            continue;
        }
        // A pack's index goes last.
        names.sort_by_key(|name| name.to_string_lossy().ends_with(".idx"));
        std::fs::create_dir_all(objects.join(&folder))?;
        for name in names {
            let target = objects.join(&folder).join(&name);
            if !target.try_exists()? {
                std::fs::rename(private.join(&folder).join(&name), target)?;
            }
        }
    }
    Ok(())
}

/// Dropping `private` removes it too, when this future is not run to its end.
async fn remove(private: Scratch) {
    let folder = private.path().to_owned();
    let removed = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(folder)).await;
    if let Ok(Err(error)) = removed {
        tracing::warn!(%error, "could not remove a background fetch's object folder");
    }
    drop(private);
}

fn unusable(cwd: &Path, error: &io::Error) -> Error {
    let detail = format!("Background Git fetch could not use its object directory: {error}");
    GitCommandError::new(OPERATION, "git fetch", cwd, detail).into()
}
