//! The index of a capture made ready while a message is typed
//! (`GitVcsDriver.ts`, `prepareCheckpoint`).
//!
//! A driver keeps one: the user's index read to HEAD, with the stat data that
//! spares `add -A` reading the unchanged files. It is made away from the work
//! tree, so no hook runs and nothing is fetched for a message nobody has sent.
//! A capture takes it only while what it was made from is unchanged, and never
//! waits for it.

use std::io::SeekFrom;
use std::sync::PoisonError;

use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

use super::*;

const PREPARE: &str = "GitVcsDriver.checkpoints.prepareCheckpoint";
/// `IN_PROCESS_INDEX_MAX_BYTES`
const INDEX_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// The trailer of an index, which tells one from another.
type Checksum = [u8; 32];

struct Prepared {
    cwd: PathBuf,
    index_path: PathBuf,
    head: String,
    config: String,
    checksum: Checksum,
    index_time: i64,
    bytes: Vec<u8>,
}

/// The last one made, shared by the clones of a driver.
#[derive(Clone, Default)]
pub(crate) struct PreparedIndex(Arc<Mutex<Option<Arc<Prepared>>>>);

impl PreparedIndex {
    fn get(&self) -> Option<Arc<Prepared>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set(&self, prepared: Prepared) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *slot = Some(Arc::new(prepared));
    }
}

/// What a capture would otherwise make its index from.
pub(super) struct Source<'a> {
    pub cwd: &'a Path,
    pub index_path: &'a Path,
    pub head: &'a str,
    pub config: &'a str,
    pub index_time: i64,
}

/// `None` for a file that is no index, or whose trailer says nothing
/// (`index.skipHash`).
async fn checksum(index: &Path) -> io::Result<Option<Checksum>> {
    let mut file = tokio::fs::File::open(index).await?;
    // A header of 12 bytes, and a SHA-1 or SHA-256 trailer at the end.
    if file.metadata().await?.len() < 44 {
        return Ok(None);
    }
    file.seek(SeekFrom::End(-32)).await?;
    let mut tail = Checksum::default();
    file.read_exact(&mut tail).await?;
    Ok(tail[12..].iter().any(|&byte| byte != 0).then_some(tail))
}

/// The bytes of an index and the time its copies are given, from one open file:
/// git replaces an index by renaming another over it.
async fn read_index(index: &Path) -> Option<(Vec<u8>, i64)> {
    let mut file = tokio::fs::File::open(index).await.ok()?;
    let found = file.metadata().await.ok()?;
    if found.len() < 44 || found.len() > INDEX_MAX_BYTES {
        return None;
    }
    let millis = seconds_of(found.modified().ok()?);
    // Below the source's time, preserving git's racy-clean check.
    let index_time = (millis - 1).div_euclid(1000);
    let mut bytes = vec![0; usize::try_from(found.len()).ok()?];
    file.read_exact(&mut bytes).await.ok()?;
    (index_time > 0).then_some((bytes, index_time))
}

impl GitDriver {
    /// Makes ready what the next capture of `cwd` starts from. Where that
    /// cannot be done safely, or fails, nothing is kept and nothing is said:
    /// the capture then does it all itself.
    pub async fn prepare_checkpoint(&self, cwd: &Path) {
        // Nothing here may wait for, or hold up, what a sent message needs.
        let aside = GitDriver {
            vcs: self.vcs.clone().apart(),
            ..self.clone()
        };
        if let Err(error) = aside.prepare(cwd).await {
            tracing::debug!(%error, "no checkpoint was prepared");
        }
    }

    async fn prepare(&self, cwd: &Path) -> Result<()> {
        let repo = self.capture_repository(cwd).await?;
        let (Some(head), Some(index_path)) = (repo.head, repo.index_path) else {
            return Ok(());
        };
        if !repo.prefix.is_empty() {
            return Ok(());
        }
        let Some((contents, index_time)) = read_index(&index_path).await else {
            return Ok(());
        };
        let config = self.capture_config(cwd).await?;
        if config.exit_code > 1
            || last_config_value(&config.stdout, "core.sparsecheckout").is_some()
        {
            return Ok(());
        }

        // Even a rewrite of an index can run a hook or look at racy files, so
        // it gets an empty work tree. Not under TMPDIR, which can be inside the
        // project and be staged by a capture.
        let directory = repo
            .common_dir
            .join(format!("t3-checkpoint-prep-{}", self.ids.v4()));
        let failed = |source| storage(cwd, "prepare", source);
        create_private_directory(&directory).await.map_err(failed)?;
        let _removed = Scratch {
            files: Vec::new(),
            directory: Some(directory.clone()),
        };
        let work_tree = directory.join("worktree");
        let index = directory.join("index");
        tokio::fs::create_dir(&work_tree).await.map_err(failed)?;
        tokio::fs::write(&index, &contents).await.map_err(failed)?;
        let Some(checksum) = checksum(&index).await.map_err(failed)? else {
            return Ok(());
        };

        // Git 2.54 runs configured hooks whatever `core.hooksPath` says. Only
        // `git config` follows `GIT_CONFIG`: without it, it sees what
        // `read-tree` will.
        let hooks = self
            .vcs
            .clone()
            .without_variable("GIT_CONFIG")
            .run(
                Invoke::new(
                    PREPARE,
                    cwd,
                    ["config", "--name-only", "--get-regexp", r"^hook\."],
                )
                .allow_failure(),
            )
            .await?;
        if hooks.exit_code != 1 || !hooks.stdout.is_empty() {
            return Ok(());
        }

        let mut hooks_path = OsString::from("core.hooksPath=");
        hooks_path.push(&work_tree);
        let away = |command: &[&str]| {
            let mut all = args([&INDEX_CONFIG]);
            all.extend(["-c".into(), hooks_path.clone()]);
            all.extend(args([
                &["-c", "hook.post-index-change.enabled=false"],
                command,
            ]));
            all
        };
        let mut env = Env::new();
        env.insert("GIT_INDEX_FILE".into(), index.clone().into());
        env.insert("GIT_WORK_TREE".into(), work_tree.clone().into());
        env.insert("GIT_NO_LAZY_FETCH".into(), "1".into());
        env.insert("GIT_ALLOW_PROTOCOL".into(), "".into());
        let read = away(&["read-tree", "--reset", &head]);
        self.vcs
            .run(Invoke::new(PREPARE, cwd, read).env(&env))
            .await?;
        if tokio::fs::metadata(&index).await.map_err(failed)?.len() > INDEX_MAX_BYTES {
            return Ok(());
        }
        let bytes = tokio::fs::read(&index).await.map_err(failed)?;

        // Flagged entries are added anew by the capture, which this cannot keep.
        let mut flagged = false;
        let mut records = Records::default();
        let mut sink = |chunk: &[u8]| {
            records.push(chunk, &mut |record| {
                flagged |= record.first().is_some_and(|&tag| is_flagged_tag(tag));
            });
        };
        let listed = away(&["ls-files", "-v", "-z"]);
        self.vcs
            .run(
                Invoke::new(PREPARE, cwd, listed)
                    .env(&env)
                    .max_output(1)
                    .on_stdout(&mut sink),
            )
            .await?;
        if flagged {
            return Ok(());
        }

        self.prepared.set(Prepared {
            cwd: cwd.to_owned(),
            index_path,
            head,
            config: config.stdout,
            checksum,
            index_time,
            bytes,
        });
        Ok(())
    }

    /// Writes the kept index to `index` if it was made from what `source`
    /// still says. `false` if there is none that may be used.
    pub(super) async fn take_prepared(&self, source: Source<'_>, index: &Path) -> bool {
        let Some(ready) = self.prepared.get() else {
            return false;
        };
        let same = ready.cwd == source.cwd
            && ready.index_path == source.index_path
            && ready.head == source.head
            && ready.config == source.config
            && matches!(
                checksum(source.index_path).await,
                Ok(Some(now)) if now == ready.checksum
            );
        same && tokio::fs::write(index, &ready.bytes).await.is_ok()
            && set_times(index, source.index_time.min(ready.index_time))
                .await
                .is_ok()
    }
}
