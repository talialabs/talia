//! What the cache asks git. An answer that is not there, for whatever reason,
//! makes the cache step aside; only a cancel is passed on.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::disk::{self, Restated, fold_case, parent_directories};
use super::{CheckoutCache, Step};
use crate::core::Exec;
use crate::driver::{GitDriver, real_path, resolve_path};
use crate::error::{Error, Result};

/// 2.42 names its system attributes file, which the fingerprint needs;
/// `git hook run` is from 2.36.
const MINIMUM_GIT: (u32, u32) = (2, 42);
/// Settings that change what a checkout writes. Read in the new worktree, so
/// that conditional includes apply.
const CHECKOUT_CONFIG: &str = "^(attr\\.tree$|core\\.(autocrlf|eol|symlinks|safecrlf|checkroundtripencoding|precomposeunicode|ignorecase|filemode|attributesfile|sparsecheckout)|filter\\.|lfs\\.|extensions\\.)";
/// Keeps cache indexes in the one format the stat rewriter reads. Private
/// builds do not run the repository's hooks.
const CACHE_INDEX_CONFIG: [&str; 7] = [
    "index.version=2",
    "index.skipHash=false",
    "core.splitIndex=false",
    "core.untrackedCache=false",
    "core.fsmonitor=false",
    "core.sparseCheckout=false",
    "core.hooksPath=/dev/null",
];
const SUBMODULE_CONFIG: &str = "submodule.recurse=false";
const MAXIMUM_LIST_BYTES: usize = 256 * 1024 * 1024;

/// What a ref names, as the cache needs it.
#[derive(Clone, Debug)]
pub struct Described {
    pub common_dir: PathBuf,
    pub commit: String,
    pub tree: String,
    pub index_hook: PathBuf,
    /// The repository's folder of the cache.
    pub bucket: PathBuf,
}

/// What differs between two trees.
pub struct Changes {
    pub count: usize,
    /// Whether a `.gitattributes` differs.
    pub attributes: bool,
    pub added: Vec<String>,
    pub deleted: Vec<String>,
    /// Added or changed: what `read-tree -m -u` writes itself.
    pub written: Vec<String>,
}

impl Changes {
    /// Whether the move can be made on a volume that ignores case: an added
    /// path must not land on a file the cached tree kept, and a new folder
    /// must not keep the cached spelling of one that differs only in case.
    pub fn fits(&self, restated: &Restated) -> bool {
        let deleted: HashSet<&str> = self.deleted.iter().map(String::as_str).collect();
        let kept = || restated.paths().filter(|file| !deleted.contains(file));
        let mut names: HashSet<String> = kept().map(fold_case).collect();
        let mut kept_folders = parent_directories(kept());
        kept_folders.extend(restated.folders().filter(|file| !deleted.contains(file)));
        let mut spellings: HashMap<String, &str> = kept_folders
            .into_iter()
            .map(|folder| (fold_case(folder), folder))
            .collect();
        for file in &self.added {
            if !names.insert(fold_case(file)) {
                return false;
            }
            for folder in parent_directories([file.as_str()]) {
                let existing = *spellings.entry(fold_case(folder)).or_insert(folder);
                if existing != folder {
                    return false;
                }
            }
        }
        true
    }
}

fn cache_settings() -> Vec<OsString> {
    CACHE_INDEX_CONFIG
        .into_iter()
        .chain([SUBMODULE_CONFIG])
        .flat_map(|setting| ["-c".into(), setting.into()])
        .collect()
}

/// The stdout of a command that succeeded and was not cut.
async fn ask(git: &GitDriver, exec: Exec<'_>) -> Result<Option<String>> {
    match git.run_git(exec.allow_failure()).await {
        Ok(ran) => Ok((ran.exit_code == 0 && !ran.stdout_truncated).then_some(ran.stdout)),
        Err(error) if error.is_cancelled() => Err(error),
        Err(_) => Ok(None),
    }
}

fn long<'a, I, S>(operation: &'static str, cwd: &'a Path, args: I) -> Exec<'a>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    Exec::new(operation, cwd, args)
        .no_timeout()
        .max_output(MAXIMUM_LIST_BYTES)
}

/// Any `filter` attribute counts, as `unset` can also name a driver.
fn names_filter(output: &str) -> bool {
    output
        .split('\0')
        .skip(1)
        .step_by(3)
        .any(|field| field == "filter")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl CheckoutCache {
    pub(super) async fn git_supported(&self, git: &GitDriver) -> Result<bool> {
        let supported = self.inner.git_supported.get_or_try_init(|| async {
            let exec = long(
                "WorktreeCheckoutCache.git.version",
                &self.inner.home,
                ["version"],
            );
            let answer = ask(git, exec).await?;
            Ok::<_, Error>(
                answer
                    .as_deref()
                    .and_then(version)
                    .is_some_and(|v| v >= MINIMUM_GIT),
            )
        });
        supported.await.copied()
    }

    pub(super) async fn describe(
        &self,
        git: &GitDriver,
        cwd: &Path,
        rev: &str,
    ) -> Step<Option<Described>> {
        let (commit, tree) = (format!("{rev}^{{commit}}"), format!("{rev}^{{tree}}"));
        let args = [
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--show-object-format",
            "--git-path",
            "hooks/post-index-change",
            &commit,
            &tree,
        ];
        let exec = long("WorktreeCheckoutCache.git.describe", cwd, args);
        let Some(stdout) = ask(git, exec).await? else {
            return Ok(None);
        };
        let lines: Vec<&str> = stdout.trim().split('\n').collect();
        let [common_dir, "sha1", index_hook, commit, tree] = lines[..] else {
            return Ok(None);
        };
        if common_dir.is_empty() || index_hook.is_empty() || commit.is_empty() || !is_tree(tree) {
            return Ok(None);
        }
        let common_dir = PathBuf::from(common_dir);
        let real = real_path(&common_dir).await;
        let key = hex(&Sha256::digest(real.as_os_str().as_encoded_bytes()));
        Ok(Some(Described {
            common_dir,
            commit: commit.to_owned(),
            tree: tree.to_owned(),
            index_hook: resolve_path(cwd, index_hook),
            bucket: self.inner.cache_dir.join(&key[..16]),
        }))
    }

    async fn system_attributes(&self, git: &GitDriver) -> Result<Option<PathBuf>> {
        let found = self.inner.system_attributes.get_or_try_init(|| async {
            let exec = long(
                "WorktreeCheckoutCache.git.systemAttributes",
                &self.inner.home,
                ["var", "GIT_ATTR_SYSTEM"],
            );
            let answer = ask(git, exec).await?;
            let path = answer.map(|path| path.trim().to_owned());
            Ok::<_, Error>(path.filter(|path| !path.is_empty()).map(PathBuf::from))
        });
        found.await.cloned()
    }

    /// Of the settings and attributes under which a checkout is written.
    /// `None` for setups the cache cannot reproduce, such as sparse checkouts.
    pub(super) async fn fingerprint(
        &self,
        git: &GitDriver,
        cwd: &Path,
        common_dir: &Path,
    ) -> Step<Option<String>> {
        let args = ["config", "--null", "--get-regexp", CHECKOUT_CONFIG];
        let exec = long("WorktreeCheckoutCache.git.fingerprint", cwd, args);
        let config = ask(git, exec).await?.unwrap_or_default();
        let pairs: Vec<(&str, &str)> = config
            .split('\0')
            .filter(|pair| !pair.is_empty())
            .map(|pair| pair.split_once('\n').unwrap_or((pair, "")))
            .collect();
        let last = |wanted: &str| {
            let found = pairs.iter().rev().find(|(key, _)| *key == wanted);
            found.map(|(_, value)| *value)
        };
        // Another source of attributes, or an object standing for another,
        // changes what git writes without changing the settings' bytes.
        if last("attr.tree").is_some() || self.has_replacements(git, cwd).await? {
            return Ok(None);
        }
        if let Some(sparse) = last("core.sparsecheckout")
            && !["false", "no", "off", "0"].contains(&sparse.to_lowercase().as_str())
        {
            return Ok(None);
        }
        let home = &self.inner.home;
        let attributes_file = match last("core.attributesfile") {
            Some("~") => Some(home.clone()),
            Some(value) => Some(match value.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => PathBuf::from(value),
            }),
            None => None,
        };
        // Git reads a relative path from each checkout, which differs between
        // the cache and the worktree.
        if attributes_file
            .as_ref()
            .is_some_and(|file| !file.is_absolute())
        {
            return Ok(None);
        }
        let users = attributes_file.unwrap_or_else(|| {
            let config_home = self.inner.xdg_config_home.clone();
            let config_home = config_home.unwrap_or_else(|| home.join(".config"));
            config_home.join("git").join("attributes")
        });
        let paths: Vec<PathBuf> = self
            .system_attributes(git)
            .await?
            .into_iter()
            .chain([common_dir.join("info").join("attributes"), users])
            .collect();
        let contents = super::blocking(move || {
            let read = |path: &PathBuf| std::fs::read(path).unwrap_or_default();
            Ok(paths.iter().map(read).collect::<Vec<_>>())
        })
        .await?;
        let mut hash = Sha256::new();
        hash.update(config.as_bytes());
        for contents in contents {
            hash.update(b"\0");
            // As upstream reads them: as text.
            hash.update(String::from_utf8_lossy(&contents).as_bytes());
        }
        Ok(Some(hex(&hash.finalize())[..16].to_owned()))
    }

    async fn has_replacements(&self, git: &GitDriver, cwd: &Path) -> Result<bool> {
        let args = ["for-each-ref", "--count=1", "refs/replace"];
        let exec = long("WorktreeCheckoutCache.git.replacements", cwd, args);
        Ok(ask(git, exec).await?.is_none_or(|found| !found.is_empty()))
    }

    pub(super) async fn changed_paths(
        &self,
        git: &GitDriver,
        cwd: &Path,
        from: &str,
        to: &str,
    ) -> Step<Option<Changes>> {
        let args = [
            "diff-tree",
            "-r",
            "-z",
            "--name-status",
            "--no-renames",
            from,
            to,
        ];
        let exec = long("WorktreeCheckoutCache.git.changes", cwd, args);
        let Some(stdout) = ask(git, exec).await? else {
            return Ok(None);
        };
        let fields: Vec<&str> = stdout.split('\0').collect();
        let mut changes = Changes {
            count: 0,
            attributes: false,
            added: Vec::new(),
            deleted: Vec::new(),
            written: Vec::new(),
        };
        for &[status, file] in fields.as_chunks::<2>().0 {
            let file = file.to_owned();
            changes.count += 1;
            // `read-tree -m -u` leaves unchanged files alone, even when their
            // attributes changed.
            if file == ".gitattributes" || file.ends_with("/.gitattributes") {
                changes.attributes = true;
            }
            if status == "A" {
                changes.added.push(file.clone());
            }
            if status == "D" {
                changes.deleted.push(file);
            } else {
                changes.written.push(file);
            }
        }
        Ok(Some(changes))
    }

    /// Whether a file of `tree` goes through a filter. A smudge filter's
    /// output can depend on the environment and the network, as with Git LFS.
    pub(super) async fn uses_filter(
        &self,
        git: &GitDriver,
        cwd: &Path,
        bucket: &Path,
        tree: &str,
    ) -> Step<bool> {
        // An index of the tree lets `check-attr` read its `.gitattributes`.
        let index = bucket.join(format!(".attributes-{}", self.inner.ids.v4()));
        let answer = async {
            let run = async |args: Vec<OsString>, stdin: Option<&[u8]>| {
                let mut exec = Exec::new("WorktreeCheckoutCache.git.filters", cwd, args)
                    .max_output(MAXIMUM_LIST_BYTES)
                    .var("GIT_INDEX_FILE", &index);
                exec.stdin = stdin;
                ask(git, exec).await
            };
            let mut read_tree = cache_settings();
            read_tree.extend(["read-tree".into(), tree.into()]);
            if run(read_tree, None).await?.is_none() {
                return Ok(true);
            }
            let Some(files) = run(vec!["ls-files".into(), "-z".into()], None).await? else {
                return Ok(true);
            };
            let check = ["check-attr", "--cached", "--all", "-z", "--stdin"];
            let check = check.map(OsString::from).to_vec();
            let output = run(check, Some(files.as_bytes())).await?;
            Ok::<_, Error>(output.is_none_or(|output| names_filter(&output)))
        }
        .await;
        super::blocking(move || {
            disk::remove_if_there(&index);
            Ok(())
        })
        .await?;
        Ok(answer?)
    }

    /// Whether git would write one of `files` through a filter. Attributes
    /// come from the cloned `.gitattributes` files, which the move leaves
    /// unchanged.
    pub(super) async fn writes_with_filter(
        &self,
        git: &GitDriver,
        cwd: &Path,
        index: &Path,
        files: &[String],
    ) -> Step<bool> {
        if files.is_empty() {
            return Ok(false);
        }
        let input: String = files
            .iter()
            .flat_map(|file| [file.as_str(), "\0"])
            .collect();
        let args = ["check-attr", "--all", "-z", "--stdin"];
        let exec = Exec::new("WorktreeCheckoutCache.git.filters", cwd, args)
            .max_output(MAXIMUM_LIST_BYTES)
            .var("GIT_INDEX_FILE", index)
            .stdin(input.as_bytes());
        let output = ask(git, exec).await?;
        Ok(output.is_none_or(|output| names_filter(&output)))
    }

    /// Moves the files and `index` of a checkout of `from` to `to`.
    pub(super) async fn move_tree(
        &self,
        git: &GitDriver,
        cwd: &Path,
        index: &Path,
        workers: &str,
        from: &str,
        to: &str,
    ) -> Result<bool> {
        let workers = format!("checkout.workers={workers}");
        let args = [
            "-c",
            &workers,
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            SUBMODULE_CONFIG,
            "read-tree",
            "-m",
            "-u",
            from,
            to,
        ];
        let exec = long("WorktreeCheckoutCache.git.update", cwd, args).var("GIT_INDEX_FILE", index);
        Ok(ask(git, exec).await?.is_some())
    }

    /// Has git write `tree` into `files`, with an index of its own at
    /// `index`. With `from`, `files` already hold that tree.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn write_tree(
        &self,
        git: &GitDriver,
        cwd: &Path,
        files: &Path,
        index: &Path,
        workers: &str,
        from: Option<&str>,
        tree: &str,
    ) -> Result<bool> {
        let mut args = cache_settings();
        args.extend(["-c".into(), format!("checkout.workers={workers}").into()]);
        let mut work_tree = OsString::from("--work-tree=");
        work_tree.push(files);
        args.extend([work_tree, "read-tree".into()]);
        match from {
            Some(from) => args.extend(["-m".into(), "-u".into(), from.into()]),
            None => args.extend(["--reset".into(), "-u".into()]),
        }
        args.push(tree.into());
        let exec = long("WorktreeCheckoutCache.git.build", cwd, args).var("GIT_INDEX_FILE", index);
        Ok(ask(git, exec).await?.is_some())
    }
}

/// The major and minor of `git version`.
fn version(stdout: &str) -> Option<(u32, u32)> {
    let rest = &stdout[stdout.find("git version ")? + "git version ".len()..];
    let mut parts = rest.split('.');
    let number = |part: &str| {
        let end = part
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(part.len());
        part[..end].parse().ok()
    };
    Some((number(parts.next()?)?, number(parts.next()?)?))
}

fn is_tree(tree: &str) -> bool {
    tree.len() == 40 && tree.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl GitDriver {
    pub(super) async fn unlock_worktree(&self, cwd: &Path, worktree: &Path) -> Result<()> {
        let args: [&OsStr; 4] = [
            "worktree".as_ref(),
            "unlock".as_ref(),
            "--".as_ref(),
            worktree.as_os_str(),
        ];
        let exec = Exec::new("WorktreeCheckoutCache.git.unlock", cwd, args).no_timeout();
        self.run_git(exec).await.map(drop)
    }

    /// Takes back the worktree that `create` registered. It keeps its lock
    /// until it is gone: unlocked first, a kill in between would leave part of
    /// a tree that reads as whole.
    pub(super) async fn roll_back(&self, cwd: &Path, worktree: &Path) {
        let args: [&OsStr; 6] = [
            "worktree".as_ref(),
            "remove".as_ref(),
            "--force".as_ref(),
            "--force".as_ref(),
            "--".as_ref(),
            worktree.as_os_str(),
        ];
        let exec = Exec::new("WorktreeCheckoutCache.git.rollback", cwd, args)
            .allow_failure()
            .no_timeout();
        let removed = self.run_git(exec).await;
        if !removed.is_ok_and(|ran| ran.exit_code == 0) {
            tracing::warn!(
                worktree = %worktree.display(),
                "could not remove a partially created worktree"
            );
        }
    }
}
