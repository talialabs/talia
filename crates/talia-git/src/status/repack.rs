//! Packs what background fetches leave. The server's git never starts auto
//! maintenance, so nothing else does (`repackFetchedObjects`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::Semaphore;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::Result;

const CAPACITY: usize = 2_048;
const INTERVAL: Duration = Duration::from_secs(60 * 60);
/// As long as git itself waits after a failed `gc --auto`.
const FAILURE_COOLDOWN: Duration = Duration::from_secs(24 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// Git's defaults for `gc.autoPackLimit` and `gc.auto`.
const PACK_LIMIT: usize = 50;
const LOOSE_LIMIT: usize = 6_700;

#[derive(Debug)]
pub(super) struct Repacks {
    not_before: Mutex<HashMap<PathBuf, Duration>>,
    running: Semaphore,
}

impl Default for Repacks {
    fn default() -> Self {
        Self {
            not_before: Mutex::default(),
            running: Semaphore::new(1),
        }
    }
}

impl Repacks {
    /// Whether `repository` may be packed `now`; if so it is not again for an
    /// hour.
    fn claim(&self, repository: &Path, now: Duration) -> bool {
        let mut due = self
            .not_before
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if due.get(repository).is_some_and(|at| now < *at) {
            return false;
        }
        if due.len() >= CAPACITY {
            due.clear();
        }
        due.insert(repository.to_owned(), now + INTERVAL);
        true
    }

    fn put_off(&self, repository: &Path, until: Duration) {
        let mut due = self
            .not_before
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        due.insert(repository.to_owned(), until);
    }
}

impl GitDriver {
    /// Starts a repack of the repository at `common_dir` when one is due,
    /// apart from the status that fetched.
    pub(super) fn schedule_repack(&self, common_dir: &Path) {
        let repacks = &self.status.repacks;
        if !repacks.claim(common_dir, self.clock.monotonic()) {
            return;
        }
        let driver = self.with_cancel(self.lifetime.clone());
        let common_dir = common_dir.to_owned();
        tokio::spawn(async move {
            let repacks = &driver.status.repacks;
            let Ok(_permit) = repacks.running.acquire().await else {
                return;
            };
            if let Err(error) = driver.repack_fetched_objects(&common_dir).await {
                // It would fail again on every poll, and can leave its
                // unfinished pack behind each time.
                let until = driver.clock.monotonic() + FAILURE_COOLDOWN;
                repacks.put_off(&common_dir, until);
                tracing::warn!(%error, "could not repack a background fetch's objects");
            }
        });
    }

    /// A geometric repack merges loose objects and small packs and leaves a
    /// large pack alone. It corrupted repositories before git 2.37, broke on
    /// alternates before 2.41, and fails in a partial clone before 2.53.
    async fn repack_fetched_objects(&self, common_dir: &Path) -> Result<()> {
        let cwd = Self::folder_of(common_dir);
        if !self.git_at_least(cwd, 41).await? {
            return Ok(());
        }
        let git = |operation: &'static str, rest: &[&str]| {
            let mut args = vec!["--git-dir".into(), common_dir.as_os_str().to_owned()];
            args.extend(rest.iter().map(std::ffi::OsString::from));
            Exec::new(operation, cwd, args)
        };
        if !self.git_at_least(cwd, 53).await? {
            let mut exec = git(
                "GitVcsDriver.repackFetchedObjects.config",
                &[
                    "config",
                    "--type=bool-or-str",
                    "--get-regexp",
                    "^(extensions\\.partialclone|remote\\..+\\.(promisor|partialclonefilter)|core\\.multipackindex)$",
                ],
            )
            .allow_failure();
            // Only `git config` honors `GIT_CONFIG`; `repack` reads every file.
            exec.unset.push("GIT_CONFIG");
            let config = self.run_git(exec).await?.stdout;
            if is_partial_clone(&config) {
                return self.index_fetched_packs(common_dir, cwd, &config).await;
            }
        }
        let count = git(
            "GitVcsDriver.repackFetchedObjects.count",
            &["count-objects", "-v"],
        );
        let counts = self.stdout(count).await?;
        let of = |name: &str| {
            let line = counts.lines().find_map(|line| line.strip_prefix(name));
            line.and_then(|number| number.parse::<usize>().ok())
                .unwrap_or(0)
        };
        if of("packs: ") <= PACK_LIMIT && of("count: ") <= LOOSE_LIMIT {
            return Ok(());
        }
        let repack = git(
            "GitVcsDriver.repackFetchedObjects",
            &["repack", "-d", "-l", "-q", "--geometric=2"],
        );
        self.run_git(repack.timeout(TIMEOUT)).await.map(|_| ())
    }

    /// Git looks for an object pack by pack, so a partial clone's many packs
    /// slow every command. A multi-pack index gives one lookup back without
    /// touching a pack.
    async fn index_fetched_packs(&self, common_dir: &Path, cwd: &Path, config: &str) -> Result<()> {
        let setting = config
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("core.multipackindex "));
        if setting == Some("false") {
            return Ok(());
        }
        let folder = common_dir.join("objects").join("pack");
        let Some((packs, bitmap)) = packs_in(&folder).await else {
            return Ok(());
        };
        // A write would drop an existing index's bitmap.
        if packs <= PACK_LIMIT || bitmap {
            return Ok(());
        }
        let indexed = indexed_packs(&folder.join("multi-pack-index")).await;
        if packs.saturating_sub(indexed) <= PACK_LIMIT {
            return Ok(());
        }
        // A write lands unused beside an incremental chain.
        let chain = folder.join("multi-pack-index.d/multi-pack-index-chain");
        if tokio::fs::try_exists(chain).await.unwrap_or(true) {
            return Ok(());
        }
        let args = [
            "--git-dir".as_ref(),
            common_dir.as_os_str(),
            "multi-pack-index".as_ref(),
            "write".as_ref(),
        ];
        let exec = Exec::new("GitVcsDriver.indexFetchedPacks", cwd, args).timeout(TIMEOUT);
        self.run_git(exec).await.map(|_| ())
    }
}

/// Lines of `git config --get-regexp`, `key value`.
fn is_partial_clone(config: &str) -> bool {
    config.lines().any(|line| {
        let Some((key, value)) = line.split_once(' ') else {
            return false;
        };
        (key == "extensions.partialclone" && !value.is_empty())
            || (key.starts_with("remote.")
                && ((key.ends_with(".promisor") && value == "true")
                    || key.ends_with(".partialclonefilter")))
    })
}

/// How many packs `folder` holds, and whether its index has a bitmap.
async fn packs_in(folder: &Path) -> Option<(usize, bool)> {
    let mut entries = tokio::fs::read_dir(folder).await.ok()?;
    let (mut packs, mut bitmap) = (0, false);
    while let Ok(Some(entry)) = entries.next_entry().await {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        packs += usize::from(name.starts_with("pack-") && name.ends_with(".pack"));
        bitmap |= name.starts_with("multi-pack-index-") && name.ends_with(".bitmap");
    }
    Some((packs, bitmap))
}

/// The count of packs a multi-pack index lists, from its header: `MIDX`, four
/// bytes, then the count.
async fn indexed_packs(index: &Path) -> usize {
    use tokio::io::AsyncReadExt as _;
    let mut header = [0; 12];
    let read = async {
        let mut file = tokio::fs::File::open(index).await?;
        file.read_exact(&mut header).await
    };
    if read.await.is_err() || header[..4] != *b"MIDX" {
        return 0;
    }
    let count = [header[8], header[9], header[10], header[11]];
    u32::from_be_bytes(count) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use talia_prims::UuidSource;

    use crate::{Env, GitDriver, GitSettings};

    #[derive(Debug)]
    struct Ids;

    impl UuidSource for Ids {
        fn v4(&self) -> String {
            "id".to_owned()
        }

        fn v7(&self) -> String {
            self.v4()
        }
    }

    #[tokio::test]
    async fn many_loose_objects_are_packed_and_few_are_left() {
        let temp = tempfile::tempdir().expect("a folder");
        let root = temp.path();
        let mut env = Env::new();
        for (key, value) in [
            ("PATH", "/usr/bin:/bin:/usr/local/bin"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ] {
            env.insert(key.into(), value.into());
        }
        env.insert("HOME".into(), root.into());
        let shell = |script: &str| {
            let output = std::process::Command::new("sh")
                .args(["-c", &format!("set -e\n{script}")])
                .current_dir(root)
                .env_clear()
                .envs(&env)
                .output()
                .expect("a shell");
            assert!(output.status.success(), "{script}");
            String::from_utf8(output.stdout).expect("text")
        };
        let git = GitDriver::new(GitSettings::new(env.clone()), Arc::new(Ids));
        let loose = || {
            let counts = shell("git count-objects");
            let count = counts.split_whitespace().next().map(str::to_owned);
            count
                .and_then(|count| count.parse::<usize>().ok())
                .expect("a count")
        };
        let common = root.join(".git");
        // Only what a ref reaches is packed.
        let commit = |folder: &str, count: usize| {
            shell(&format!(
                "mkdir {folder} && i=0; while [ $i -lt {count} ]; do echo {folder} $i > {folder}/$i; \
                 i=$((i+1)); done; git add {folder} && git -c user.name=t \
                 -c user.email=t@example.com commit -qm {folder}"
            ));
        };

        shell("git init -q");
        commit("few", 10);
        let before = loose();
        git.repack_fetched_objects(&common).await.expect("counted");
        assert_eq!(loose(), before);

        commit("many", super::LOOSE_LIMIT);
        git.repack_fetched_objects(&common).await.expect("packed");
        // Only git 2.41 or newer repacks.
        if git.git_at_least(root, 41).await.expect("a version") {
            assert_eq!(loose(), 0);
        }
    }
}
