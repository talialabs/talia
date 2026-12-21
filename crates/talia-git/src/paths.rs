//! Where a folder's repository is (`resolveRepositoryPaths`). Upstream caches
//! this for ten minutes; here it is read each time.

use std::path::{Path, PathBuf};

use crate::core::Exec;
use crate::driver::{GitDriver, real_path, resolve_path, strip_newline};
use crate::error::Result;

#[derive(Clone, Debug)]
pub(crate) struct RepositoryPaths {
    pub common_dir: PathBuf,
    /// `None` in a bare repository.
    pub worktree_root: Option<PathBuf>,
    pub is_at_repository_root: Option<bool>,
}

fn worktree_root(cwd: &Path, output: &str) -> Option<PathBuf> {
    (!output.is_empty()).then(|| resolve_path(cwd, output))
}

impl GitDriver {
    pub(crate) async fn repository_paths(&self, cwd: &Path) -> Result<Option<RepositoryPaths>> {
        const OPERATION: &str = "GitVcsDriver.resolveRepositoryPaths.layout";
        let exec = Exec::new(
            OPERATION,
            cwd,
            ["rev-parse", "--git-common-dir", "--show-toplevel"],
        )
        .stable()
        .allow_failure();
        let layout = self.run_git(exec).await?;
        // `--show-toplevel` fails outside a work tree, and a newline in either
        // path splits the output further; both fall back to separate reads.
        let fields: Vec<&str> = strip_newline(&layout.stdout).split('\n').collect();
        let plain = layout.exit_code == 0 && fields.len() == 2;
        let plain = plain && fields.iter().all(|field| !field.is_empty());
        let common_dir = if plain {
            let physical = real_path(cwd).await;
            real_path(&resolve_path(&physical, fields[0])).await
        } else {
            match self.common_dir(cwd).await? {
                Some(common) => common,
                None => return Ok(None),
            }
        };
        let root = if plain {
            worktree_root(cwd, fields[1])
        } else if layout.exit_code == 0 {
            let exec = Exec::new(
                "GitVcsDriver.resolveRepositoryPaths.worktreeRoot",
                cwd,
                ["rev-parse", "--show-toplevel"],
            )
            .allow_failure();
            let ran = self.run_git(exec).await?;
            (ran.exit_code == 0)
                .then(|| worktree_root(cwd, strip_newline(&ran.stdout)))
                .flatten()
        } else {
            None
        };
        // Git reports physical roots, so resolve project aliases to compare.
        let is_at_repository_root = match &root {
            None => None,
            Some(root) => tokio::fs::canonicalize(cwd)
                .await
                .ok()
                .map(|physical| physical == *root),
        };
        Ok(Some(RepositoryPaths {
            common_dir,
            worktree_root: root,
            is_at_repository_root,
        }))
    }

    /// The folder git runs in to read a repository by its common directory.
    pub(crate) fn folder_of(common_dir: &Path) -> &Path {
        match common_dir.parent() {
            Some(parent) if common_dir.ends_with(".git") => parent,
            _ => common_dir,
        }
    }
}
