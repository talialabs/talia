//! Moving every open layer of a stack onto the one below it
//! (`githubStackRebase.ts`). GitHub has no request for it, and updating the
//! pull requests one at a time replays the old commits of the lower layers. It
//! is done in a repository made for it and removed after it, never in a
//! person's checkout.
//!
//! No hook runs there, where upstream runs the ones of the person's
//! configuration: a relative `core.hooksPath` would take them from the branch
//! that is checked out, which is someone's code. For the same reason only the
//! commands that go to the remote are given the token.
//!
//! What `git rebase` leaves out without a word is looked for before a layer is
//! pushed ([`Scratch::keeps_everything`]), where upstream pushes it.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use talia_git::{Done, GitDriver, Invoke};

/// How long one git command may take.
const STEP: Duration = Duration::from_secs(120);

/// How the folders begin that a stack is rebased in.
const FOLDER: &str = "talia-stack-rebase-";
/// After this long without a git command in it a folder is one that a killed
/// server left. A command may take [`STEP`], and a layer has a few.
const LEFT_SECONDS: i64 = 60 * 60;

/// One open pull request of the stack, at the head that was read.
pub(crate) struct Layer {
    pub number: u64,
    pub branch: String,
    pub head: String,
}

pub(crate) struct Cascade<'a> {
    pub git: &'a GitDriver,
    /// `https://{host}/{owner}/{name}.git`.
    pub remote: String,
    pub token: &'a str,
    /// The branch under the whole stack.
    pub base: &'a str,
    /// The open layers, the lowest first.
    pub layers: &'a [Layer],
    /// The head of the merged layer directly below the lowest open one.
    pub merged_head: Option<&'a str>,
    /// The time, in milliseconds.
    pub now: i64,
}

/// The layers below the one a cascade is at.
#[derive(Clone, Default)]
struct Below {
    /// How many there are, which is upstream's count of the rebased ones.
    count: usize,
    /// Those of them whose branch this cascade moved. One that already sat on
    /// the layer below it was not pushed.
    moved: Vec<u64>,
}

/// Where a cascade stopped. The layers below are on GitHub as rebased, the one
/// named and those above it are as they were, unless `note` says otherwise.
pub(crate) struct Stopped {
    number: u64,
    below: Below,
    why: Why,
    /// What is known of the branch whose push failed.
    note: Option<&'static str>,
}

const CHANGED_MEANWHILE: &str =
    "Its branch was changed by someone else meanwhile and was not overwritten.";
const MAYBE_MOVED: &str = "Whether that push arrived is not known; look at its branch on GitHub.";

enum Why {
    Conflict,
    /// The rebase itself went well, but dropped something of the layer.
    Loses,
    /// Git would go to another address than the repository's, which this is.
    Elsewhere(String),
    /// What was being done, and what git said, which only the log gets.
    Git(&'static str, String),
}

impl Stopped {
    pub fn cause(&self) -> Option<&str> {
        match &self.why {
            Why::Conflict | Why::Loses | Why::Elsewhere(_) => None,
            Why::Git(_, cause) => Some(cause),
        }
    }

    /// Upstream's words, and after them which branches moved: upstream only
    /// counts the layers.
    pub fn detail(&self) -> String {
        let number = self.number;
        let count = self.below.count;
        let mut detail = match &self.why {
            Why::Conflict => format!(
                "PR #{number} conflicts with the layer below it. {count} layers were rebased; resolve #{number} with `gh stack rebase` and push."
            ),
            Why::Loses => format!(
                "Rebasing PR #{number} would lose or undo changes it holds, so it was not pushed. {count} layers were rebased; rebase #{number} yourself and look at the result before you push."
            ),
            Why::Elsewhere(remote) => format!(
                "Git's configuration on talia's machine sends {remote} to another address, so the stack was not rebased. Look for `insteadOf`, `pushInsteadOf` and `remote.origin` in `git config --global --list`."
            ),
            Why::Git(step, _) => format!(
                "Stack rebase stopped at PR #{number} while {step}. {count} layers were rebased."
            ),
        };
        if let Some(note) = self.note {
            detail = format!("{detail} {note}");
        }
        if count > 0 {
            let moved: Vec<String> = self.below.moved.iter().map(|at| format!("#{at}")).collect();
            if !moved.is_empty() {
                detail = format!("{detail} Pushed: {}.", moved.join(", "));
            } else if self.note != Some(MAYBE_MOVED) {
                detail = format!("{detail} No branch was moved.");
            }
        }
        detail
    }
}

/// The repository of one cascade, and what every git command in it is given.
struct Scratch<'a> {
    git: GitDriver,
    dir: &'a Path,
    /// Its `.git`.
    inside: PathBuf,
    /// Entries of configuration, which Git reads after its files.
    config: Vec<(String, String)>,
    /// The entry with the token, for the commands that go to the remote.
    token: (String, String),
}

impl Scratch<'_> {
    fn invoke<'i>(&'i self, args: &[&str]) -> Invoke<'i> {
        // Those that go to the remote are run where none of the branch's files
        // are: a credential helper that the person's configuration names by a
        // relative path would be one of them, and gets the token.
        let networked = matches!(args.first(), Some(&("fetch" | "push" | "ls-remote")));
        let (dir, token) = match networked {
            true => (self.inside.as_path(), Some(&self.token)),
            false => (self.dir, None),
        };
        let config: Vec<_> = token.into_iter().chain(&self.config).collect();
        let mut invoke = Invoke::new("cascadeRebaseStack", dir, args)
            .timeout(STEP)
            .var("GIT_TERMINAL_PROMPT", "0")
            // The pointers are all that a rebase needs of large files.
            .var("GIT_LFS_SKIP_SMUDGE", "1")
            .var("GIT_CONFIG_COUNT", config.len().to_string());
        if networked {
            // Git does not look for the repository from inside it here
            // (`safe.bareRepository`).
            invoke = invoke.var("GIT_DIR", &self.inside);
        }
        for (index, (name, value)) in config.into_iter().enumerate() {
            invoke = invoke
                .var(&format!("GIT_CONFIG_KEY_{index}"), name)
                .var(&format!("GIT_CONFIG_VALUE_{index}"), value);
        }
        invoke
    }

    /// A command that has to succeed.
    async fn run(&self, args: &[&str]) -> Result<Done, String> {
        let done = self.git.run(self.invoke(args)).await;
        done.map_err(|error| error.to_string())
    }

    /// One whose exit code is an answer.
    async fn ask(&self, args: &[&str]) -> Result<Done, String> {
        let done = self.git.run(self.invoke(args).allow_failure()).await;
        done.map_err(|error| error.to_string())
    }

    /// The commit a branch is at on the remote now, `None` when it is gone.
    async fn branch_at(&self, branch: &str) -> Result<Option<String>, String> {
        let name = format!("refs/heads/{branch}");
        let listed = self.run(&["ls-remote", "origin", &name]).await?;
        Ok(listed.stdout.lines().find_map(|line| {
            let (commit, found) = line.split_once('\t')?;
            (found == name).then(|| commit.to_owned())
        }))
    }

    /// Whether what is fetched from and pushed to is `remote` itself, and not
    /// what the person's configuration makes of it.
    async fn goes_to(&self, remote: &str) -> Result<bool, String> {
        let fetched = self.run(&["remote", "get-url", "--all", "origin"]).await?;
        let pushed = ["remote", "get-url", "--push", "--all", "origin"];
        let pushed = self.run(&pushed).await?;
        Ok(fetched.stdout.trim_end() == remote && pushed.stdout.trim_end() == remote)
    }

    /// Whether the rebased commits that are checked out come to what merging
    /// the layer at `head` with `onto` comes to. `git rebase` leaves out merge
    /// commits, with what was changed while merging, and every commit whose
    /// patch `upstream` has, also one that made a change again after it had
    /// been taken back.
    async fn keeps_everything(
        &self,
        upstream: &str,
        onto: &str,
        head: &str,
    ) -> Result<bool, String> {
        // Not `upstream` itself: a layer below that was changed on its own is
        // not under this one.
        let fork = self.ask(&["merge-base", upstream, head]).await?;
        if fork.exit_code == 0 {
            let fork = format!("--merge-base={}", fork.stdout.trim());
            let merged = ["merge-tree", "--write-tree", &fork, onto, head];
            let merged = self.ask(&merged).await?;
            if merged.exit_code == 0 {
                let rebased = self.run(&["rev-parse", "HEAD^{tree}"]).await?;
                return Ok(merged.stdout.trim() == rebased.stdout.trim());
            }
        }
        // They conflict as a whole, or Git is older than 2.40.
        let (theirs, ours) = (
            self.of_both(upstream, head, "--left-only").await?,
            self.of_both(upstream, head, "--right-only").await?,
        );
        Ok(ours <= theirs && !self.merged_by_hand(upstream, onto, head).await?)
    }

    /// How many commits of one side have their patch on the other side too.
    async fn of_both(&self, upstream: &str, head: &str, side: &str) -> Result<usize, String> {
        let both = format!("{upstream}...{head}");
        let listed = ["rev-list", "--cherry-mark", "--no-merges", side, &both];
        let listed = self.run(&listed).await?;
        let marked = listed.stdout.lines().filter(|line| line.starts_with('='));
        Ok(marked.count())
    }

    /// Whether a merge commit of the layer has changes of its own.
    async fn merged_by_hand(&self, upstream: &str, onto: &str, head: &str) -> Result<bool, String> {
        const PLAIN: [&str; 2] = ["--no-ext-diff", "--no-textconv"];
        let merges = ["rev-list", "--merges", "--parents", head, "--not", upstream];
        let merges = self.run(&[&merges[..], &[onto]].concat()).await?;
        for merge in merges.stdout.lines() {
            let names: Vec<&str> = merge.split_whitespace().collect();
            let Some(commit) = names.first() else {
                continue;
            };
            // Only a merge of two can be made again to compare, and only since
            // Git 2.36.
            let show = ["show", "--remerge-diff", "--name-only", "--format=", commit];
            let again = match names.len() {
                3 => Some(self.ask(&[&show[..1], &PLAIN, &show[1..]].concat()).await?),
                _ => None,
            };
            let shown = match again.filter(|shown| shown.exit_code == 0) {
                Some(shown) => shown,
                None => {
                    let combined = ["diff-tree", "--cc", "--no-commit-id", commit];
                    let combined = [&combined[..1], &PLAIN, &combined[1..]].concat();
                    self.run(&combined).await?
                }
            };
            if !shown.stdout.trim().is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Pushes a layer's branch, from the head that was read to `rebased`.
    async fn push(&self, layer: &Layer, rebased: &str) -> Result<(), Unpushed> {
        let Layer { branch, head, .. } = layer;
        let lease = format!("--force-with-lease=refs/heads/{branch}:{head}");
        let update = format!("{rebased}:refs/heads/{branch}");
        let push = ["push", "--quiet", &lease, "origin", &update];
        let (cause, refused) = match self.ask(&push).await {
            Ok(done) if done.exit_code == 0 => return Ok(()),
            Ok(done) => {
                let refused = surely_refused(&done.stderr);
                (done.stderr, refused)
            }
            Err(cause) => (cause, false),
        };
        // A push whose answer was lost, or that ran out of time, may have
        // arrived, or may do so after this look.
        let note = match self.branch_at(branch).await {
            Ok(Some(now)) if now == rebased => return Ok(()),
            Ok(Some(now)) if now == *head => (!refused).then_some(MAYBE_MOVED),
            Ok(_) => Some(CHANGED_MEANWHILE),
            Err(_) if refused => None,
            Err(_) => Some(MAYBE_MOVED),
        };
        Err(Unpushed { cause, note })
    }
}

/// A push that failed, and what is known of its branch.
struct Unpushed {
    cause: String,
    note: Option<&'static str>,
}

/// Whether a push that failed with these words certainly changed nothing: the
/// remote said so of the branch, or Git never got to send it.
fn surely_refused(said: &str) -> bool {
    said.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("! [rejected]")
            || line.starts_with("! [remote rejected]")
            || line.starts_with("fatal: unable to access ")
            || line.starts_with("fatal: Authentication failed ")
            || line.starts_with("fatal: could not read Username ")
    })
}

/// Removes the folders in `parent` that servers of `user` left when they were
/// killed.
fn remove_left(parent: &Path, user: u32, now: i64) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_str().is_some_and(|name| name.starts_with(FOLDER)) {
            continue;
        }
        let folder = entry.path();
        // Of the entry itself, so that a link is none.
        let Ok(found) = fs::symlink_metadata(&folder) else {
            continue;
        };
        // Every command that changes the clone writes a file in its `.git`.
        let inside = fs::symlink_metadata(folder.join(".git"));
        let used = inside.map_or(found.mtime(), |inside| inside.mtime().max(found.mtime()));
        if found.is_dir() && found.uid() == user && now / 1_000 - used > LEFT_SECONDS {
            let _ = fs::remove_dir_all(&folder);
        }
    }
}

impl Cascade<'_> {
    /// Stops at the first layer that fails. A branch is only overwritten while
    /// it still is at the head that was read.
    pub async fn run(&self) -> Result<(), Stopped> {
        let Some(first) = self.layers.first() else {
            return Ok(());
        };
        let preparing = |number, step, cause| Stopped {
            number,
            below: Below::default(),
            why: Why::Git(step, cause),
            note: None,
        };
        let now = self.now;
        let held = tokio::task::spawn_blocking(move || {
            let user = rustix::process::geteuid().as_raw();
            remove_left(&std::env::temp_dir(), user, now);
            // The code may be private, and others have accounts here.
            tempfile::Builder::new()
                .prefix(FOLDER)
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir()
        });
        let held = held.await.map_err(std::io::Error::from).flatten();
        let held = held.map_err(|error| preparing(first.number, "preparing", error.to_string()))?;
        let done = self.in_folder(held.path()).await;
        // A clone can be large.
        let _ = tokio::task::spawn_blocking(move || drop(held)).await;
        done
    }

    async fn in_folder(&self, dir: &Path) -> Result<(), Stopped> {
        let Some(first) = self.layers.first() else {
            return Ok(());
        };
        // The token stays in this process's header, outside URLs, arguments
        // and the repository's configuration.
        let authorization = format!(
            "AUTHORIZATION: basic {}",
            STANDARD.encode(format!("x-access-token:{}", self.token))
        );
        let entry = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let mut scratch = Scratch {
            git: self.git.without_hooks(),
            dir,
            inside: dir.join(".git"),
            // In the command's environment, where the token is not an argument.
            token: (format!("http.{}.extraheader", self.remote), authorization),
            config: vec![
                entry("user.name", "T3 Code"),
                entry("user.email", "noreply@t3.codes"),
                // The commits are made under that name, which no key of the
                // person's signs for.
                entry("commit.gpgsign", "false"),
                // May be a program too.
                entry("core.fsmonitor", "false"),
                // Of several rules Git takes the one that names the most of an
                // address, so these end what the person's make of it: sending
                // GitHub to SSH is common, and there another key would push.
                (
                    format!("url.{}.insteadOf", self.remote),
                    self.remote.clone(),
                ),
                (
                    format!("url.{}.pushInsteadOf", self.remote),
                    self.remote.clone(),
                ),
            ],
        };
        let before = |step| {
            move |cause| Stopped {
                number: first.number,
                below: Below::default(),
                why: Why::Git(step, cause),
                note: None,
            }
        };

        scratch
            .run(&["init", "--quiet"])
            .await
            .map_err(before("preparing"))?;
        scratch
            .run(&["remote", "add", "origin", &self.remote])
            .await
            .map_err(before("preparing"))?;
        // Those Git's configuration defines are turned off by name, here with
        // the rest: a command's entries take the place of the driver's. Some
        // of it may hold for this remote alone.
        let configured = self.git.configured_hooks(dir).await;
        let configured = configured.map_err(|error| before("preparing")(error.to_string()))?;
        scratch.config.extend(
            configured
                .iter()
                .map(|hook| (format!("hook.{}.enabled", hook.name), "false".to_owned())),
        );
        let direct = scratch.goes_to(&self.remote).await;
        if !direct.map_err(before("preparing"))? {
            return Err(Stopped {
                number: first.number,
                below: Below::default(),
                why: Why::Elsewhere(self.remote.clone()),
                note: None,
            });
        }
        let refspec = |branch: &str| format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
        let mut fetched = vec![refspec(self.base)];
        fetched.extend(self.layers.iter().map(|layer| refspec(&layer.branch)));
        let mut fetch = vec!["fetch", "--quiet", "--no-tags", "origin"];
        fetch.extend(fetched.iter().map(String::as_str));
        scratch.run(&fetch).await.map_err(before("fetching"))?;

        let base = format!("origin/{}", self.base);
        // A squash or rebase merge leaves the merged layer's commits outside
        // the base's history.
        let mut merged_parent = None;
        if let Some(merged) = self.merged_head {
            let ancestor = ["merge-base", "--is-ancestor", merged, &first.head];
            let found = scratch.ask(&ancestor).await;
            if found.map_err(before("reading the fork point"))?.exit_code == 0 {
                merged_parent = Some(merged.to_owned());
            }
        }
        let mut parent_old = base.clone();
        let mut parent_new = base;
        let mut below = Below::default();
        for (index, layer) in self.layers.iter().enumerate() {
            let at = |step| {
                let below = below.clone();
                move |cause| Stopped {
                    number: layer.number,
                    below,
                    why: Why::Git(step, cause),
                    note: None,
                }
            };
            let stopped = |why| Stopped {
                number: layer.number,
                below: below.clone(),
                why,
                note: None,
            };
            // What is not the layer's own: below the lowest the merged layer
            // or the fork point, above it the head that was read.
            let upstream = match (index, &merged_parent) {
                (0, Some(merged)) => merged.clone(),
                (0, None) => {
                    let found = scratch.run(&["merge-base", &parent_old, &layer.head]).await;
                    found
                        .map_err(at("reading the fork point"))?
                        .stdout
                        .trim()
                        .to_owned()
                }
                _ => parent_old.clone(),
            };
            scratch
                .run(&["checkout", "--quiet", "--detach", &layer.head])
                .await
                .map_err(at("checking out"))?;
            let onto = ["rebase", "--quiet", "--onto", &parent_new, &upstream];
            let rebase = scratch.ask(&onto).await.map_err(at("rebasing"))?;
            if rebase.exit_code != 0 {
                let unmerged = scratch.ask(&["ls-files", "--unmerged"]).await;
                let unmerged = unmerged.is_ok_and(|listed| !listed.stdout.trim().is_empty());
                let _ = scratch.ask(&["rebase", "--abort"]).await;
                return Err(match unmerged {
                    true => stopped(Why::Conflict),
                    false => at("rebasing")(rebase.stderr),
                });
            }
            let head = scratch.run(&["rev-parse", "HEAD"]).await;
            let rebased = head.map_err(at("rebasing"))?.stdout.trim().to_owned();
            if rebased != layer.head {
                let keeps = scratch.keeps_everything(&upstream, &parent_new, &layer.head);
                if !keeps.await.map_err(at("comparing"))? {
                    return Err(stopped(Why::Loses));
                }
                if let Err(Unpushed { cause, note }) = scratch.push(layer, &rebased).await {
                    return Err(Stopped {
                        note,
                        ..at("pushing")(cause)
                    });
                }
                below.moved.push(layer.number);
            }
            below.count += 1;
            parent_old.clone_from(&layer.head);
            parent_new = rebased;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::time::SystemTime;

    use super::*;

    #[test]
    fn only_our_own_old_folders_are_removed() {
        let parent = tempfile::tempdir().unwrap();
        let at = |name: &str| parent.path().join(name);
        let old = |path: &Path| {
            let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
            fs::File::open(path)
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        };
        let folder = |name: &str| {
            fs::create_dir_all(at(name).join(".git")).unwrap();
            fs::write(at(name).join(".git/config"), "").unwrap();
        };
        for name in [
            "talia-stack-rebase-old",
            "talia-stack-rebase-used",
            "t3-stack-rebase-old",
        ] {
            folder(name);
            old(&at(name).join(".git"));
            old(&at(name));
        }
        // A file that comes and goes in `.git` is a sign that it is used.
        fs::write(at("talia-stack-rebase-used/.git/index.lock"), "").unwrap();
        folder("talia-stack-rebase-new");
        fs::write(at("talia-stack-rebase-file"), "").unwrap();
        old(&at("talia-stack-rebase-file"));
        folder("elsewhere");
        old(&at("elsewhere/.git"));
        old(&at("elsewhere"));
        symlink(at("elsewhere"), at("talia-stack-rebase-link")).unwrap();

        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let now = i64::try_from(now.unwrap().as_millis()).unwrap();
        let user = rustix::process::geteuid().as_raw();
        remove_left(parent.path(), user + 1, now);
        assert!(at("talia-stack-rebase-old").exists(), "of another user");
        remove_left(parent.path(), user, now);
        assert!(!at("talia-stack-rebase-old").exists());
        for kept in ["used", "new", "file", "link"] {
            assert!(at(&format!("talia-stack-rebase-{kept}")).exists(), "{kept}");
        }
        assert!(at("elsewhere/.git/config").exists());
        assert!(at("t3-stack-rebase-old").exists());
    }

    #[test]
    fn a_push_is_only_said_to_be_refused_when_it_was() {
        for (said, refused) in [
            (
                " ! [remote rejected] a -> b (protected branch hook declined)",
                true,
            ),
            (" ! [rejected] a -> b (stale info)", true),
            (
                "fatal: unable to access 'https://github.com/A/B.git/': 403",
                true,
            ),
            (
                " ! [remote failure] a -> b (remote failed to report status)",
                false,
            ),
            ("error: RPC failed; HTTP 502 curl 22", false),
            ("fatal: the remote end hung up unexpectedly", false),
        ] {
            assert_eq!(surely_refused(said), refused, "{said}");
        }
    }
}
