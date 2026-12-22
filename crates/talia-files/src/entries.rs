//! `projects.searchEntries`, `projects.listEntries` and
//! `projects.listIgnoredFiles` (`WorkspaceEntries.ts`).

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use talia_git::Invoke;

use crate::Files;
use crate::entries_errors::EntriesError;
use crate::errno::{NodeError, defect};
use crate::host::expand_home;
use crate::node_path;
use crate::search::{ContentQuery, ContentResult, IndexError, Kind, Listing, blocking};

const IGNORED_FILES_LIMIT: usize = 200;

/// A `projects.searchEntries` payload.
pub(crate) struct Search {
    pub cwd: String,
    pub query: String,
    pub limit: usize,
    pub kind: Option<Kind>,
    pub image_only: bool,
}

pub(crate) fn index_error(cwd: &str, error: IndexError) -> EntriesError {
    let cwd = cwd.to_owned();
    match error {
        IndexError::Create { reason } => EntriesError::Create { cwd, reason },
        IndexError::Search { reason } => EntriesError::Search { cwd, reason },
        IndexError::ScanTimedOut => EntriesError::ScanTimedOut { cwd },
    }
}

/// The paths of one `ls-files -z` listing that the list may offer: files with
/// the query in them, the first in JavaScript's order of strings.
struct Smallest {
    query: String,
    paths: Vec<String>,
    pending: Vec<u8>,
    truncated: bool,
}

impl Smallest {
    fn push(&mut self, chunk: &[u8]) {
        self.pending.extend_from_slice(chunk);
        let mut start = 0;
        while let Some(length) = self.pending[start..].iter().position(|b| *b == 0) {
            let path = String::from_utf8_lossy(&self.pending[start..start + length]);
            start += length + 1;
            if !path.is_empty() && !path.ends_with('/') && path.to_lowercase().contains(&self.query)
            {
                self.paths.push(path.into_owned());
                if self.paths.len() > IGNORED_FILES_LIMIT * 4 {
                    self.keep_smallest();
                }
            }
        }
        self.pending.drain(..start);
    }

    fn keep_smallest(&mut self) {
        self.paths
            .sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
        if self.paths.len() > IGNORED_FILES_LIMIT {
            self.truncated = true;
            self.paths.truncate(IGNORED_FILES_LIMIT);
        }
    }
}

impl Files {
    /// `normalizeWorkspaceRoot`: the folder as an absolute path, which must
    /// be there.
    pub(crate) async fn workspace_root(&self, cwd: &str) -> Result<String, EntriesError> {
        let root = node_path::resolve(&self.process_cwd, &expand_home(cwd, &self.home));
        blocking(move || match std::fs::metadata(&root) {
            Ok(info) if info.is_dir() => Ok(root),
            Ok(_) => Err(EntriesError::RootNotDirectory { root }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Err(EntriesError::RootMissing { root })
            }
            Err(error) => {
                let error = NodeError::new(&error, "stat", &root);
                let cause = defect(
                    "PlatformError",
                    &format!("{}: FileSystem.stat ({root})", error.platform_reason()),
                    Some(error.defect()),
                );
                Err(EntriesError::RootStat { root, cause })
            }
        })
        .await
    }

    pub(crate) async fn search(&self, search: Search) -> Result<Listing, EntriesError> {
        let root = self.workspace_root(&search.cwd).await?;
        let query = crate::nested::strip_path_prefix(&search.query).to_owned();
        let clock = Arc::clone(&self.env.get().clock);
        self.indexes.mark_searched(clock.as_ref(), &root, false);
        let mut found = self
            .indexes
            .with(&self.git, &clock, &root, false, async |index| {
                index
                    .search(&query, search.limit, search.kind, search.image_only)
                    .await
            })
            .await
            .map_err(|error| index_error(&root, error))?;
        if search.kind == Some(Kind::Directory) || search.image_only {
            return Ok(found);
        }
        let mut entries =
            crate::nested::find(&self.git, &root, &search.query, &found.entries).await;
        if entries.is_empty() {
            return Ok(found);
        }
        entries.append(&mut found.entries);
        let truncated = found.truncated || entries.len() > search.limit;
        entries.truncate(search.limit);
        Ok(Listing { entries, truncated })
    }

    /// Whether the content index of `cwd` is built, starting it if there is
    /// none. True when `cwd` has none to wait for.
    pub(crate) async fn content_ready(&self, cwd: &str) -> bool {
        let Ok(root) = self.workspace_root(cwd).await else {
            return true;
        };
        let clock = Arc::clone(&self.env.get().clock);
        self.indexes
            .with(&self.git, &clock, &root, true, async |index| {
                Ok(index.is_content_ready().await)
            })
            .await
            .unwrap_or(true)
    }

    /// `use_index` off takes the path of an index still being built.
    pub(crate) async fn search_in_files(
        &self,
        cwd: &str,
        query: &ContentQuery,
        use_index: bool,
    ) -> Result<ContentResult, EntriesError> {
        let root = self.workspace_root(cwd).await?;
        let clock = Arc::clone(&self.env.get().clock);
        self.indexes.mark_searched(clock.as_ref(), &root, true);
        self.indexes
            .with(&self.git, &clock, &root, true, async |index| {
                index.search_contents(query, use_index).await
            })
            .await
            .map_err(|error| index_error(&root, error))
    }

    pub(crate) async fn list(
        &self,
        cwd: &str,
        directory: Option<String>,
    ) -> Result<Value, EntriesError> {
        let root = self.workspace_root(cwd).await?;
        if let Some(directory) = directory {
            return crate::directory::list(&self.git, &self.process_cwd, root, directory).await;
        }
        let clock = Arc::clone(&self.env.get().clock);
        self.indexes.mark_searched(clock.as_ref(), &root, false);
        self.indexes
            .with(&self.git, &clock, &root, false, async |index| {
                index.list().await
            })
            .await
            .map(|listing| listing.wire())
            .map_err(|error| index_error(&root, error))
    }

    pub(crate) async fn list_ignored(&self, cwd: &str, query: &str) -> Result<Value, EntriesError> {
        let root = self.workspace_root(cwd).await?;
        let mut found = Smallest {
            query: query.to_lowercase(),
            paths: Vec::new(),
            pending: Vec::new(),
            truncated: false,
        };
        let done = {
            let mut sink = |chunk: &[u8]| found.push(chunk);
            // `--directory` reports a folder holding nothing but ignored files
            // as one `name/`, which is how build output drops out.
            let invoke = Invoke::new(
                "WorkspaceEntries.listIgnoredFiles",
                root.as_ref(),
                [
                    "-c",
                    "core.fsmonitor=false",
                    "ls-files",
                    "--others",
                    "--ignored",
                    "--exclude-standard",
                    "--directory",
                    "--no-empty-directory",
                    "-z",
                ],
            )
            .allow_failure()
            .timeout(Duration::from_secs(10))
            .max_output(1)
            .on_stdout(&mut sink);
            self.git.attempt(invoke).await
        };
        if done.is_none_or(|done| done.exit_code != 0) {
            return Ok(json!({ "files": [], "truncated": false }));
        }
        found.keep_smallest();
        let files: Vec<Value> = blocking(move || {
            found
                .paths
                .into_iter()
                .filter_map(|path| {
                    // Following a link could stall on a slow or remote target.
                    let info = std::fs::symlink_metadata(node_path::join(&root, &path)).ok()?;
                    info.is_file()
                        .then(|| json!({ "path": path, "byteLength": info.len() }))
                })
                .collect()
        })
        .await;
        Ok(json!({ "files": files, "truncated": found.truncated }))
    }

    /// `WorkspaceEntries.refresh`: what follows a change to `cwd`. A passive
    /// one follows a run and only keeps an index searched in the last minutes.
    pub async fn refresh(&self, cwd: &str, passive: bool) {
        let root = self
            .workspace_root(cwd)
            .await
            .unwrap_or_else(|_| cwd.to_owned());
        let clock = Arc::clone(&self.env.get().clock);
        self.indexes
            .refresh(&self.git, &clock, &root, passive)
            .await;
    }
}
