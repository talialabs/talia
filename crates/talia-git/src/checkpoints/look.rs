//! What changed in a folder while a restore was under way, or since one was cut
//! off: nobody holds the person's editor back meanwhile.

use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};

use super::*;

impl GitDriver {
    /// Snapshots the folders of [`Self::save_files`] once more, as
    /// `checkpoint_ref`.
    pub async fn save_again(
        &self,
        saved: &[SavedFolder],
        checkpoint_ref: &str,
        target: &str,
        exclude_paths: &[String],
    ) -> Result<()> {
        for (at, folder) in saved.iter().enumerate() {
            let capture = Capture {
                cwd: folder.cwd.clone(),
                checkpoint_ref: checkpoint_ref.to_owned(),
                exclude_paths: match at {
                    0 => exclude_paths.to_vec(),
                    _ => Vec::new(),
                },
                ..Capture::default()
            };
            let target = { self.resolve_checkpoint_commit(&folder.cwd, target) }.await?;
            let before = BeforeRestore { target };
            self.capture_alone(&capture, Some(&before), &mut None)
                .await?;
        }
        Ok(())
    }

    /// The files of the checkpoint `now` that none of `states` has so, without those
    /// that git ignored when the folder was `saved`. A state that is not there does
    /// not count; without any, nothing is new.
    pub async fn new_files(
        &self,
        saved: &SavedFolder,
        now: &str,
        states: &[&str],
    ) -> Result<Vec<PathBuf>> {
        let mut new: Option<BTreeSet<Vec<u8>>> = None;
        for state in states {
            if !self.has_checkpoint_ref(&saved.cwd, state).await? {
                continue;
            }
            // Nothing is lost with a file that somebody deleted.
            let names = self.changed_names(&saved.cwd, state, now, &["--diff-filter=d"]);
            let mut names: BTreeSet<_> = names.await?.into_iter().collect();
            if let Some(new) = &new {
                names.retain(|name| new.contains(name));
            }
            new = Some(names);
        }
        let new = new.unwrap_or_default().into_iter();
        let new = new.filter(|name| !saved.ignores(name));
        Ok(new.map(|name| OsString::from_vec(name).into()).collect())
    }

    pub async fn has_same_files(&self, cwd: &Path, one: &str, other: &str) -> Result<bool> {
        Ok(self.changed_names(cwd, one, other, &[]).await?.is_empty())
    }

    async fn changed_names(
        &self,
        cwd: &Path,
        from: &str,
        to: &str,
        options: &[&str],
    ) -> Result<Vec<Vec<u8>>> {
        let command = [
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            "--relative",
        ];
        let command = args([&command, options, &[from, to]]);
        self.names(RESTORE, cwd, command, &Env::new()).await
    }

    /// Whether the file `name` of the checkpoint `now` is only the start of what
    /// `state` has there: git was stopped while it wrote it.
    pub async fn is_cut_short(
        &self,
        cwd: &Path,
        now: &str,
        state: &str,
        name: &Path,
    ) -> Result<bool> {
        let Some((length, start)) = self.start_of(cwd, now, name, u64::MAX).await? else {
            return Ok(false);
        };
        let whole = self.start_of(cwd, state, name, length).await?;
        Ok(whole == Some((length, start)))
    }

    /// How many of the first `most` bytes a file has, and their digest.
    async fn start_of(
        &self,
        cwd: &Path,
        checkpoint_ref: &str,
        name: &Path,
        most: u64,
    ) -> Result<Option<(u64, Vec<u8>)>> {
        let mut file = OsString::from(format!("{checkpoint_ref}:./"));
        file.push(name);
        let (mut left, mut digest) = (most, Sha256::new());
        let mut sink = |chunk: &[u8]| {
            let taken = usize::try_from(left).map_or(chunk.len(), |left| left.min(chunk.len()));
            digest.update(&chunk[..taken]);
            left -= taken as u64;
        };
        let read: [OsString; 3] = ["cat-file".into(), "blob".into(), file];
        let read = Invoke::new(RESTORE, cwd, read).allow_failure();
        let done = self
            .vcs
            .run(read.max_output(1).on_stdout(&mut sink))
            .await?;
        Ok((done.exit_code == 0).then(|| (most - left, digest.finalize().to_vec())))
    }

    /// Makes the checkpoint `name`: the files of `before`, but `files` as `now` has
    /// them.
    pub async fn overlay_checkpoint(
        &self,
        cwd: &Path,
        name: &str,
        before: &str,
        (now, files): (&str, &[PathBuf]),
    ) -> Result<()> {
        let id = self.ids.v4();
        let index = { self.git_common_dir(cwd).await? }.join(format!("t3-restore-index-{id}"));
        let env = Env::from([("GIT_INDEX_FILE".into(), index.clone().into())]);
        let _scratch = Scratch {
            files: vec![index.clone(), index.with_added_extension("lock")],
            directory: None,
        };
        let run = async |command: Vec<OsString>| {
            let mut command = Invoke::new(RESTORE, cwd, command).env(&env);
            for (key, value) in IDENTITY {
                command = command.var(key, value);
            }
            let done = self.vcs.run(command).await?;
            Ok::<_, Error>(done.stdout.trim().to_owned())
        };
        run(args([&INDEX_CONFIG, &["read-tree", before]])).await?;
        let list = args([&["ls-tree", "-r", "-z", now]]);
        let prefix = self.prefix(RESTORE, cwd).await?;
        let mut records = Vec::new();
        for entry in self.names(RESTORE, cwd, list, &Env::new()).await? {
            let mut parts = entry.splitn(2, |byte| *byte == b'\t');
            let (Some(what), Some(name)) = (parts.next(), parts.next()) else {
                continue;
            };
            if files.iter().any(|it| it.as_os_str().as_bytes() == name) {
                records.extend_from_slice(what);
                records.push(b'\t');
                records.extend_from_slice(prefix.as_bytes());
                records.extend_from_slice(name);
                records.push(0);
            }
        }
        self.index_info(RESTORE, cwd, &env, &records).await?;
        let tree = run(args([&INDEX_CONFIG, DURABLE_WRITE, &["write-tree"]])).await?;
        let commit = ["commit-tree", &tree, "-m", name];
        let commit = run(args([DURABLE_WRITE, &commit])).await?;
        self.mark_checkpoint(cwd, &commit, name).await
    }

    /// Remembers under the ref `name` what git ignored when the folder was saved.
    pub async fn keep_ignored(&self, saved: &SavedFolder, name: &str) -> Result<()> {
        let mut ignored: Vec<_> = saved.ignored.iter().map(Vec::as_slice).collect();
        ignored.sort_unstable();
        let mut list = ignored.join(&0);
        list.push(0);
        let write = args([DURABLE_WRITE, &["hash-object", "-w", "--stdin"]]);
        let write = Invoke::new(RESTORE, &saved.cwd, write).stdin(&list);
        let blob = self.vcs.run(write).await?;
        self.mark_checkpoint(&saved.cwd, blob.stdout.trim(), name)
            .await
    }

    /// What [`Self::keep_ignored`] remembers: nothing if it is not there.
    pub async fn kept_ignored(&self, cwd: &Path, name: &str) -> Result<SavedFolder> {
        let command = args([&["cat-file", "blob", name]]);
        let ignored = self.names(RESTORE, cwd, command, &Env::new()).await;
        Ok(SavedFolder {
            cwd: cwd.to_owned(),
            ignored: { ignored.or_else(ignore_unless_cancelled)?.into_iter() }
                .filter(|name| !name.is_empty())
                .collect(),
        })
    }
}
