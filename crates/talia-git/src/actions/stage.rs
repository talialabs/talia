//! What a commit takes into the index first (`stageCommitChanges`): all of the
//! work tree, or the chosen files and nothing else.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use futures_util::{StreamExt, TryStreamExt};
use regex::Regex;

use crate::as_stored::{AsStored, all_but, filters_off};
use crate::core::Exec;
use crate::driver::{GitDriver, real_path, resolve_path, split_nul, strip_newline};
use crate::error::{Error, GitCommandError, Result};
use crate::process::Env;
use crate::text::ascii_trim;

use super::refusal;

/// What a scratch index needs so that it never shares another's parts.
pub(super) const PRIVATE_INDEX: [&str; 4] = [
    "-c",
    "core.splitIndex=false",
    "-c",
    "splitIndex.sharedIndexExpire=never",
];

const AS_STORED: &str = "GitVcsDriver.commit.asStored";

/// `git diff` as a commit sees it: the whole index, submodules included.
pub(super) const COMMIT_DIFF: [&str; 6] = [
    "-c",
    "diff.relative=false",
    "diff",
    "--no-ext-diff",
    "--no-textconv",
    "--ignore-submodules=none",
];

/// A boundary line of a conflict among the lines a diff adds, which it marks
/// with `~`.
static BOUNDARY: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::unwrap_used, reason = "the pattern is a constant")]
    Regex::new(r"(?m)^~(<+|>+)[ \t\r\n]").unwrap()
});

/// The chosen files, as further git commands are told of them.
#[derive(Debug)]
pub(super) struct Selection {
    pub files: Vec<String>,
    pub from_stdin: bool,
    pub args: Vec<OsString>,
    pub stdin: Option<Vec<u8>>,
}

impl Selection {
    /// Names each file from the top of the repository, as status gave it.
    pub(super) fn new(files: &[String], from_stdin: bool) -> Self {
        let pathspecs = files.iter().map(|file| format!(":(top,literal){file}"));
        let (args, stdin) = if from_stdin {
            let mut input = pathspecs.collect::<Vec<_>>().join("\0");
            input.push('\0');
            let args = ["--pathspec-from-file=-", "--pathspec-file-nul"];
            (args.map(Into::into).to_vec(), Some(input.into_bytes()))
        } else {
            let mut args = vec![OsString::from("--")];
            args.extend(pathspecs.map(OsString::from));
            (args, None)
        };
        Self {
            files: files.to_vec(),
            from_stdin,
            args,
            stdin,
        }
    }

    pub(super) fn with_stdin<'a>(&'a self, exec: Exec<'a>) -> Exec<'a> {
        match &self.stdin {
            Some(stdin) => exec.stdin(stdin),
            None => exec,
        }
    }
}

/// The `--stage` records of each path, each still ending in a NUL.
pub(super) fn entries_by_path(listing: &str) -> BTreeMap<String, String> {
    let mut entries = BTreeMap::<String, String>::new();
    for record in listing.split('\0') {
        let Some((_, path)) = record.split_once('\t') else {
            continue;
        };
        let held = entries.entry(path.to_owned()).or_default();
        held.push_str(record);
        held.push('\0');
    }
    entries
}

/// `conflict-marker-size`, as git reads the attribute.
fn marker_size(attribute: Option<&str>) -> usize {
    let attribute = attribute.unwrap_or_default();
    let digits = attribute
        .char_indices()
        .take_while(|(at, c)| c.is_ascii_digit() || (*at == 0 && matches!(c, '+' | '-')))
        .count();
    // Past 64 bits git reads -1, and it then keeps the low 32 bits.
    let Ok(number) = attribute[..digits].parse::<i128>() else {
        let too_long = attribute[..digits].contains(|c: char| c.is_ascii_digit());
        return if too_long { usize::MAX } else { 7 };
    };
    let long = i64::try_from(number).unwrap_or(-1);
    let size = long as i32;
    usize::try_from(size)
        .ok()
        .filter(|size| *size > 0)
        .unwrap_or(7)
}

impl GitDriver {
    /// The paths `rev-parse --git-path` gives for `names`, one command for all
    /// of them unless a path holds a newline.
    pub(super) async fn git_paths(
        &self,
        operation: &'static str,
        cwd: &Path,
        names: &[&str],
    ) -> Result<Vec<String>> {
        let read = async |names: &[&str]| {
            let mut args = vec!["rev-parse"];
            args.extend(names.iter().flat_map(|name| ["--git-path", name]));
            let listed = self.stdout(Exec::new(operation, cwd, args)).await?;
            Ok::<_, Error>(strip_newline(&listed).to_owned())
        };
        let together: Vec<String> = read(names).await?.split('\n').map(str::to_owned).collect();
        if together.len() == names.len() && together.iter().all(|path| !path.is_empty()) {
            return Ok(together);
        }
        let mut alone = Vec::new();
        for name in names {
            alone.push(read(&[name]).await?);
        }
        Ok(alone)
    }

    /// Git's relative paths start at the physical folder, even when the project
    /// is reached through a link.
    pub(super) async fn git_file(&self, cwd: &Path, path: &str) -> PathBuf {
        resolve_path(&real_path(cwd).await, path)
    }

    /// Before `reset`: a commit of some files must not discard the state of a
    /// merge, a cherry-pick or a revert.
    async fn refuse_during_an_operation(&self, cwd: &Path) -> Result<()> {
        const OPERATION: &str = "GitVcsDriver.commit.mergeHead";
        const HEADS: [(&str, &str); 4] = [
            ("MERGE_HEAD", "merge"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
            // A conflicted `cherry-pick --no-commit` of several commits writes
            // only the sequencer.
            ("sequencer", "cherry-pick or revert"),
        ];
        let names = HEADS.map(|(head, _)| head);
        let paths = self.git_paths(OPERATION, cwd, &names).await?;
        for ((head, operation), path) in HEADS.iter().zip(&paths) {
            let exists = tokio::fs::try_exists(self.git_file(cwd, path).await)
                .await
                .map_err(|error| GitCommandError {
                    cause: Some(Box::new(("PlatformError", error.to_string()))),
                    ..refusal(
                        OPERATION,
                        "git commit",
                        cwd,
                        "Could not check whether a merge, cherry-pick or revert is in progress.",
                    )
                })?;
            // Reftable keeps these two as refs, with no file of their own.
            let as_ref = !exists && matches!(*head, "CHERRY_PICK_HEAD" | "REVERT_HEAD");
            if exists || (as_ref && self.is_ref(cwd, head).await?) {
                return Err(refusal(
                    "GitVcsDriver.commit",
                    "git commit",
                    cwd,
                    format!(
                        "Cannot commit selected files during a {operation}. Commit all files to finish the {operation}."
                    ),
                )
                .into());
            }
        }
        Ok(())
    }

    async fn is_ref(&self, cwd: &Path, name: &str) -> Result<bool> {
        let exec = Exec::new(
            "GitVcsDriver.commit.operationRef",
            cwd,
            [
                "-c",
                "core.warnAmbiguousRefs=false",
                "rev-parse",
                "--verify",
                "--quiet",
                "--symbolic-full-name",
                name,
            ],
        )
        .allow_failure();
        Ok(ascii_trim(&self.stdout(exec).await?) == name)
    }

    /// The staged files that an ignore rule covers. `read-tree`, `reset` and
    /// `add -A` would each lose or refuse them.
    async fn staged_ignored(
        &self,
        cwd: &Path,
        files: &[String],
        env: &Env,
    ) -> Result<BTreeMap<String, String>> {
        // `ls-files` takes no pathspecs on stdin, so in command lines of a size
        // that every system takes.
        let mut chunks: Vec<Vec<String>> = Vec::new();
        let mut length = 0;
        for file in files {
            let pathspec = format!(":(top,literal){file}");
            let units = pathspec.encode_utf16().count();
            match chunks.last_mut() {
                Some(chunk) if length + units <= 8_000 => {
                    length += units + 1;
                    chunk.push(pathspec);
                }
                _ => {
                    length = units;
                    chunks.push(vec![pathspec]);
                }
            }
        }
        let listed = futures_util::stream::iter(chunks)
            .map(|chunk| async move {
                let mut args = vec![
                    "ls-files",
                    "--cached",
                    "--ignored",
                    "--exclude-standard",
                    "--stage",
                    "--full-name",
                    "-z",
                    "--",
                ];
                args.extend(chunk.iter().map(String::as_str));
                let exec = Exec::new("GitVcsDriver.commit.stagedIgnored", cwd, args)
                    .env(env)
                    .max_output(usize::MAX);
                self.stdout(exec).await
            })
            .buffered(4)
            .try_collect::<Vec<_>>()
            .await?;
        let mut entries = BTreeMap::new();
        for listing in listed {
            for (path, record) in entries_by_path(&listing) {
                // An unmerged path has stages 1 to 3, not one forced entry.
                let single = record.find('\0') == Some(record.len() - 1);
                let merged = record
                    .split_once('\t')
                    .is_some_and(|(entry, _)| entry.ends_with(" 0"));
                if single && merged {
                    entries.insert(path, record);
                }
            }
        }
        Ok(entries)
    }

    /// Brings the index to what the commit is to hold. With `env`, that is an
    /// index of our own, and the repository's is only read. Returns the chosen
    /// files when some were chosen.
    pub(super) async fn stage_changes(
        &self,
        cwd: &Path,
        files: Option<&[String]>,
        env: Option<&Env>,
    ) -> Result<Option<Selection>> {
        let config: &[&str] = if env.is_some() { &PRIVATE_INDEX } else { &[] };
        let none = Env::new();
        let env_or_none = env.unwrap_or(&none);
        // Not of upstream, which runs the filters while a thread arrives.
        let list = self.as_stored_list(cwd).await?;
        let (top, as_stored) = match &list {
            Some(list) => (
                list.top.as_path(),
                self.as_stored(list, env_or_none, &[]).await?,
            ),
            None => (cwd, Vec::new()),
        };
        match files.filter(|files| !files.is_empty()) {
            Some(files) => {
                self.refuse_as_stored(cwd, top, &as_stored, files).await?;
                Ok(Some(self.stage_selected(cwd, files, env, config).await?))
            }
            None => {
                let off = filters_off(&as_stored);
                self.refuse_conflict_markers(cwd, env_or_none, &off).await?;
                const ADD: &str = "GitVcsDriver.commit.addAll";
                if as_stored.is_empty() {
                    let args = [config, &["add", "-A"]].concat();
                    let exec = Exec::new(ADD, cwd, args).env(env_or_none);
                    self.run_git(exec).await?;
                    return Ok(None);
                }
                let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
                let args = [config, &["add", "-A"], &from].concat();
                let others = all_but(&as_stored);
                let exec = Exec::new(ADD, cwd, args).env(env_or_none).stdin(&others);
                self.run_git(exec).await?;
                let config: Vec<String> = config
                    .iter()
                    .skip(1)
                    .step_by(2)
                    .map(|it| (*it).to_owned())
                    .collect();
                self.index_as_stored(top, &as_stored, env_or_none, &config)
                    .await?;
                Ok(None)
            }
        }
    }

    /// A commit of chosen files has Git read each of them again, through its
    /// filter. One that is still as Git stores it would be encrypted twice, say.
    async fn refuse_as_stored(
        &self,
        cwd: &Path,
        top: &Path,
        as_stored: &[AsStored],
        files: &[String],
    ) -> Result<()> {
        let chosen = |file: &&AsStored| files.iter().any(|it| file.path.starts_with(it));
        let chosen: Vec<&AsStored> = as_stored.iter().filter(chosen).collect();
        let paths: Vec<&Path> = chosen.iter().map(|file| file.path.as_path()).collect();
        let wrong = match self.filtered_ids(top, &paths).await {
            Ok(would_be) => {
                let mut both = chosen.iter().zip(&would_be);
                both.find(|(file, id)| file.id != **id)
                    .map(|(file, _)| file)
            }
            // Some filters fail on what they have filtered before.
            Err(Error::Exit(_)) => chosen.first(),
            Err(error) => return Err(error),
        };
        let Some(wrong) = wrong else {
            return Ok(());
        };
        let path = wrong.path.display();
        let detail = format!(
            "{path} came with a moved thread and is still as Git stores it, before its filter {}. Commit all files, which keeps it as it is, or check it out again first, once the filter is set up.",
            wrong.filter
        );
        Err(refusal(AS_STORED, "git commit", cwd, detail).into())
    }

    async fn stage_selected(
        &self,
        cwd: &Path,
        files: &[String],
        env: Option<&Env>,
        config: &[&str],
    ) -> Result<Selection> {
        // Git takes `--pathspec-from-file` from 2.25.
        let from_stdin = self.git_at_least(cwd, 25).await?;
        let selection = Selection::new(files, from_stdin);
        let none = Env::new();
        let staged_ignored = match env {
            Some(env) => {
                let ignored = self.staged_ignored(cwd, files, env).await?;
                let head = Exec::new(
                    "GitVcsDriver.prepareCommitContext.head",
                    cwd,
                    ["rev-parse", "--verify", "--quiet", "HEAD"],
                )
                .allow_failure();
                let tree = match self.run_git(head).await?.exit_code {
                    0 => "HEAD",
                    _ => "--empty",
                };
                // Of the index in `env`, which is ours. Upstream notes that even
                // then `reset` would clear a merge's state, and so reads the tree.
                let args = [config, &["read-tree", tree]].concat();
                let exec = Exec::new("GitVcsDriver.prepareCommitContext.readTree", cwd, args);
                self.run_git(exec.env(env)).await?;
                ignored
            }
            None => {
                self.refuse_during_an_operation(cwd).await?;
                let ignored = self.staged_ignored(cwd, files, &none).await?;
                // A deletion already staged no longer matches `add` until its
                // index entry is back. The work tree is not touched.
                let mut args = vec![OsString::from("reset"), "--quiet".into()];
                args.extend(selection.args.iter().cloned());
                let exec = Exec::new("GitVcsDriver.commit.reset", cwd, args);
                self.run_git(selection.with_stdin(exec)).await?;
                ignored
            }
        };
        let env = env.unwrap_or(&none);
        if !staged_ignored.is_empty() {
            // `add -u` refreshes the restored entries without tripping over
            // ignored parent folders.
            let records: String = staged_ignored.values().map(String::as_str).collect();
            let args = [config, &["update-index", "-z", "--index-info"]].concat();
            let exec = Exec::new("GitVcsDriver.commit.restoreStagedIgnored", cwd, args)
                .env(env)
                .stdin(records.as_bytes());
            self.run_git(exec).await?;
            let paths: Vec<String> = staged_ignored.keys().cloned().collect();
            let ignored = Selection::new(&paths, from_stdin);
            let mut args: Vec<OsString> = config.iter().map(Into::into).collect();
            args.extend(["add".into(), "-u".into()]);
            args.extend(ignored.args.iter().cloned());
            let exec = Exec::new("GitVcsDriver.commit.addSelectedIgnored", cwd, args).env(env);
            self.run_git(ignored.with_stdin(exec)).await?;
        }
        let remaining: Vec<String> = files
            .iter()
            .filter(|file| !staged_ignored.contains_key(*file))
            .cloned()
            .collect();
        if !remaining.is_empty() {
            let added = Selection::new(&remaining, from_stdin);
            let mut args: Vec<OsString> = config.iter().map(Into::into).collect();
            args.extend(["add".into(), "-A".into()]);
            args.extend(added.args.iter().cloned());
            let exec = Exec::new("GitVcsDriver.commit.addSelected", cwd, args).env(env);
            self.run_git(added.with_stdin(exec)).await?;
        }
        Ok(selection)
    }

    /// `add -A` would mark unmerged paths resolved. `config` is for the first
    /// look, which reads files that seem changed.
    async fn refuse_conflict_markers(
        &self,
        cwd: &Path,
        env: &Env,
        config: &[String],
    ) -> Result<()> {
        const OPERATION: &str = "GitVcsDriver.commit.conflictMarkers";
        let config = config.iter().flat_map(|entry| ["-c", entry.as_str()]);
        let args = config.chain([
            "-c",
            "diff.relative=false",
            "diff",
            "--name-only",
            "--diff-filter=U",
            "-z",
        ]);
        let exec = Exec::new("GitVcsDriver.commit.unmergedPaths", cwd, args).env(env);
        let unmerged: Vec<String> = split_nul(&self.stdout(exec).await?, false)
            .into_iter()
            .filter(|file| !file.is_empty())
            .collect();
        if unmerged.is_empty() {
            return Ok(());
        }
        // `check-attr` reads paths from its own folder; these start at the top.
        let exec = Exec::new(OPERATION, cwd, ["rev-parse", "--show-toplevel"]);
        let root = PathBuf::from(strip_newline(&self.stdout(exec).await?));
        let input = format!("{}\0", unmerged.join("\0"));
        let exec = Exec::new(
            OPERATION,
            &root,
            ["check-attr", "-z", "--stdin", "conflict-marker-size"],
        )
        .env(env)
        .stdin(input.as_bytes())
        .max_output(usize::MAX);
        let attributes = self.stdout(exec).await?;
        let attributes: Vec<&str> = attributes.split('\0').collect();
        let mut conflicted = Vec::new();
        for (index, file) in unmerged.iter().enumerate() {
            // Git merges text under `-diff`, yet `diff --check` skips what it
            // calls binary. So the lines added to "ours", read as text.
            let pathspec = format!(":(top,literal){file}");
            let exec = Exec::new(
                OPERATION,
                cwd,
                [
                    "-c",
                    "diff.relative=false",
                    "diff",
                    "--ours",
                    "--text",
                    "--no-color",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--submodule=short",
                    "--unified=0",
                    "--output-indicator-new=~",
                    "--",
                    &pathspec,
                ],
            )
            .env(env)
            .max_output(usize::MAX);
            let added = self.stdout(exec).await.map_err(|error| match error {
                Error::Cancelled => Error::Cancelled,
                error => GitCommandError {
                    cause: Some(Box::new((error.tag(), error.to_string()))),
                    ..refusal(
                        OPERATION,
                        "git commit",
                        cwd,
                        format!("Could not check {file} for conflict markers."),
                    )
                }
                .into(),
            })?;
            let size = marker_size(attributes.get(index * 3 + 2).copied());
            // A lone `=======` is content, such as under a heading.
            let (mut opens, mut closes) = (false, false);
            for found in BOUNDARY.captures_iter(&added) {
                let marker = found.get(1).map_or("", |m| m.as_str());
                if marker.len() == size {
                    opens |= marker.starts_with('<');
                    closes |= marker.starts_with('>');
                }
            }
            if opens && closes {
                conflicted.push(file.as_str());
            }
        }
        if conflicted.is_empty() {
            return Ok(());
        }
        Err(refusal(
            "GitVcsDriver.commit",
            "git commit",
            cwd,
            format!(
                "Cannot commit with unresolved merge conflicts in {}. Resolve them, then commit.",
                conflicted.join(", ")
            ),
        )
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::marker_size;

    #[test]
    fn marker_sizes() {
        for (attribute, size) in [
            (None, 7),
            (Some("unspecified"), 7),
            (Some("32"), 32),
            (Some("10x"), 10),
            (Some("-4"), 7),
            (Some("0"), 7),
            (Some("4294967299"), 3),
        ] {
            assert_eq!(marker_size(attribute), size, "{attribute:?}");
        }
    }
}
