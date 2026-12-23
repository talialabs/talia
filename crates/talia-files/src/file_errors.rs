//! The errors of reading and writing a file, as `ws.ts` turns them into
//! `ProjectReadFileError` and `ProjectWriteFileError`.

use serde_json::{Map, Value, json};

use crate::errno::defect;

/// A system call that did not work.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Failed {
    pub operation: &'static str,
    pub resolved: String,
    /// The path the call was about.
    pub at: String,
    pub cause: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FileError {
    /// `WorkspacePathOutsideRootError`.
    OutsideRoot,
    /// `WorkspaceFileSystemOperationError`.
    Operation(Box<Failed>),
    /// `WorkspaceFilePathEscapeError`.
    Escape {
        resolved_root: String,
        resolved: String,
    },
    /// `WorkspacePathNotFileError`.
    NotFile { resolved: String },
    /// `WorkspaceBinaryFileError`.
    Binary { resolved: String },
    /// `UnknownWorkspaceError`, already encoded.
    UnknownWorkspace(Value),
    /// Talia's own: the file is not as the client last read it.
    Changed,
    /// Talia's own: git did not finish the worktree that the file is in. The
    /// sentence for the user.
    Unfinished(String),
}

impl FileError {
    /// The wire error. `verb` is "read" or "write", `cwd` and `relative_path`
    /// are the request's.
    pub(crate) fn wire(self, tag: &str, verb: &str, cwd: &str, relative_path: &str) -> Value {
        if let Self::Unfinished(why) = self {
            return json!({
                "_tag": tag,
                "cwd": cwd,
                "relativePath": relative_path,
                "failure": "operation_failed",
                "message": why,
            });
        }
        if self == Self::Changed {
            return json!({
                "_tag": "ProjectFileChangedError",
                "cwd": cwd,
                "relativePath": relative_path,
                "message": format!(
                    "'{relative_path}' has changed since it was read. Nothing was written."
                ),
            });
        }
        let mut fields = Map::new();
        fields.insert("_tag".to_owned(), tag.into());
        fields.insert("cwd".to_owned(), cwd.into());
        fields.insert("relativePath".to_owned(), relative_path.into());
        let mut put = |name: &str, value: &str| fields.insert(name.to_owned(), value.into());
        let cause = match self {
            Self::OutsideRoot => {
                put("failure", "workspace_path_outside_root");
                defect(
                    "WorkspacePathOutsideRootError",
                    &format!(
                        "Workspace file path must be relative to the project root: {relative_path}"
                    ),
                    None,
                )
            }
            Self::Operation(failed) => {
                let Failed {
                    operation,
                    resolved,
                    at,
                    cause,
                } = *failed;
                put("failure", "operation_failed");
                put("resolvedPath", &resolved);
                put("operation", operation);
                put("operationPath", &at);
                defect(
                    "WorkspaceFileSystemOperationError",
                    &format!(
                        "Workspace file operation '{operation}' failed at '{at}' for resolved path '{resolved}' (requested as '{relative_path}' in '{cwd}')."
                    ),
                    Some(cause),
                )
            }
            Self::Escape {
                resolved_root,
                resolved,
            } => {
                put("failure", "resolved_path_outside_root");
                put("resolvedPath", &resolved);
                put("resolvedWorkspaceRoot", &resolved_root);
                defect(
                    "WorkspaceFilePathEscapeError",
                    &format!(
                        "Workspace file '{relative_path}' resolves outside workspace root '{cwd}': {resolved}"
                    ),
                    None,
                )
            }
            Self::NotFile { resolved } => {
                put("failure", "path_not_file");
                put("resolvedPath", &resolved);
                defect(
                    "WorkspacePathNotFileError",
                    &format!(
                        "Workspace path '{relative_path}' in '{cwd}' is not a file: {resolved}"
                    ),
                    None,
                )
            }
            Self::Binary { resolved } => {
                put("failure", "binary_file");
                put("resolvedPath", &resolved);
                defect(
                    "WorkspaceBinaryFileError",
                    &format!(
                        "Workspace file '{relative_path}' in '{cwd}' is binary and cannot be previewed as text."
                    ),
                    None,
                )
            }
            // Returned above.
            Self::Changed | Self::Unfinished(_) => Value::Null,
            Self::UnknownWorkspace(refusal) => {
                put("failure", "workspace_path_outside_root");
                refusal
            }
        };
        fields.insert(
            "message".to_owned(),
            format!("Failed to {verb} workspace file '{relative_path}' in '{cwd}'.").into(),
        );
        fields.insert("cause".to_owned(), cause);
        Value::Object(fields)
    }
}
