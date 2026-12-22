//! Upstream's `WorkspaceEntries` errors and how `ws.ts` puts them in
//! `ProjectSearchEntriesError`, `ProjectSearchContentsError` and
//! `ProjectListEntriesError`.

use serde_json::{Map, Value};

use crate::errno::defect;

#[derive(Debug, Clone)]
pub(crate) enum EntriesError {
    /// `WorkspaceRootNotExistsError`.
    RootMissing { root: String },
    /// `WorkspaceRootStatFailedError`.
    RootStat { root: String, cause: Value },
    /// `WorkspaceRootNotDirectoryError`.
    RootNotDirectory { root: String },
    /// `WorkspaceEntriesReadDirectoryError`, from listing one folder.
    ReadDirectory(Box<ReadDirectory>),
    /// `WorkspaceSearchIndexCreateFailed`.
    Create { cwd: String, reason: String },
    /// `WorkspaceSearchIndexSearchFailed`.
    Search { cwd: String, reason: String },
    /// `WorkspaceSearchIndexScanTimedOut`.
    ScanTimedOut { cwd: String },
}

#[derive(Debug, Clone)]
pub(crate) struct ReadDirectory {
    pub cwd: String,
    pub partial: String,
    pub parent: String,
    pub cause: Value,
}

/// How long upstream waits for an index, as its error writes it.
const SCAN_TIMEOUT: &str = "15 seconds";

struct Context<'a> {
    failure: &'static str,
    normalized: &'a str,
    timeout: Option<&'static str>,
    detail: Option<String>,
    cause: Value,
}

impl EntriesError {
    fn context(&self) -> Context<'_> {
        match self {
            Self::RootMissing { root } => Context {
                failure: "workspace_root_not_found",
                normalized: root,
                timeout: None,
                detail: None,
                cause: defect(
                    "WorkspaceRootNotExistsError",
                    &format!("Workspace root does not exist: {root}"),
                    None,
                ),
            },
            Self::RootStat { root, cause } => Context {
                failure: "workspace_root_stat_failed",
                normalized: root,
                timeout: None,
                detail: Some("validate-existing".to_owned()),
                cause: defect(
                    "WorkspaceRootStatFailedError",
                    &format!("Failed to stat workspace root '{root}' during 'validate-existing'."),
                    Some(cause.clone()),
                ),
            },
            Self::RootNotDirectory { root } => Context {
                failure: "workspace_root_not_directory",
                normalized: root,
                timeout: None,
                detail: None,
                cause: defect(
                    "WorkspaceRootNotDirectoryError",
                    &format!("Workspace root is not a directory: {root}"),
                    None,
                ),
            },
            Self::ReadDirectory(failed) => {
                let ReadDirectory {
                    cwd,
                    partial,
                    parent,
                    cause,
                } = failed.as_ref();
                let message = format!(
                    "Failed to read workspace directory '{parent}' while browsing '{partial}' from '{cwd}'."
                );
                Context {
                    failure: "directory_list_failed",
                    normalized: cwd,
                    timeout: None,
                    detail: Some(message.clone()),
                    cause: defect(
                        "WorkspaceEntriesReadDirectoryError",
                        &message,
                        Some(cause.clone()),
                    ),
                }
            }
            Self::Create { cwd, reason } => Context {
                failure: "search_index_create_failed",
                normalized: cwd,
                timeout: None,
                detail: Some(reason.clone()),
                cause: defect(
                    "WorkspaceSearchIndexCreateFailed",
                    &format!("Failed to create the workspace search index for '{cwd}'."),
                    None,
                ),
            },
            Self::Search { cwd, reason } => Context {
                failure: "search_index_search_failed",
                normalized: cwd,
                timeout: None,
                detail: Some(reason.clone()),
                cause: defect(
                    "WorkspaceSearchIndexSearchFailed",
                    &format!("Workspace search failed for '{cwd}'."),
                    None,
                ),
            },
            Self::ScanTimedOut { cwd } => Context {
                failure: "search_index_scan_timed_out",
                normalized: cwd,
                timeout: Some(SCAN_TIMEOUT),
                detail: None,
                cause: defect(
                    "WorkspaceSearchIndexScanTimedOut",
                    &format!(
                        "Workspace search index for '{cwd}' did not finish scanning within {SCAN_TIMEOUT}"
                    ),
                    None,
                ),
            },
        }
    }

    /// Upstream's error as the `cause` of another.
    pub(crate) fn defect(&self) -> Value {
        self.context().cause
    }

    /// The error on the wire: `_tag`, the fields naming the request, then
    /// what went wrong.
    fn wire(&self, tag: &str, request: Vec<(&str, Value)>, message: String) -> Value {
        let context = self.context();
        let mut fields = Map::new();
        fields.insert("_tag".into(), tag.into());
        for (name, value) in request {
            fields.insert(name.into(), value);
        }
        fields.insert("failure".into(), context.failure.into());
        fields.insert("normalizedCwd".into(), context.normalized.into());
        if let Some(timeout) = context.timeout {
            fields.insert("timeout".into(), timeout.into());
        }
        if let Some(detail) = context.detail {
            fields.insert("detail".into(), detail.into());
        }
        fields.insert("message".into(), message.into());
        fields.insert("cause".into(), context.cause);
        fields.into()
    }

    pub(crate) fn search_wire(
        &self,
        tag: &str,
        what: &str,
        cwd: &str,
        query: &str,
        limit: u64,
    ) -> Value {
        self.wire(
            tag,
            vec![
                ("cwd", cwd.into()),
                ("queryLength", query.encode_utf16().count().into()),
                ("limit", limit.into()),
            ],
            format!("Failed to search workspace {what} in '{cwd}'."),
        )
    }

    pub(crate) fn list_wire(&self, cwd: &str) -> Value {
        self.wire(
            "ProjectListEntriesError",
            vec![("cwd", cwd.into())],
            format!("Failed to list workspace entries in '{cwd}'."),
        )
    }
}
