//! The errors of reading and writing a file, as `ws.ts` turns them into
//! `ProjectReadFileError` and `ProjectWriteFileError`.

use serde_json::{Map, Value};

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
}

impl FileError {
    /// The wire error. `verb` is "read" or "write", `cwd` and `relative_path`
    /// are the request's.
    pub(crate) fn wire(self, tag: &str, verb: &str, cwd: &str, relative_path: &str) -> Value {
        let mut fields = Map::new();
        fields.insert("_tag".to_owned(), tag.into());
        fields.insert("cwd".to_owned(), cwd.into());
        fields.insert("relativePath".to_owned(), relative_path.into());
        let mut put = |name: &str, value: &str| fields.insert(name.to_owned(), value.into());
        let (name, message, cause) = match self {
            Self::OutsideRoot => {
                put("failure", "workspace_path_outside_root");
                (
                    "WorkspacePathOutsideRootError",
                    format!(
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
                (
                    "WorkspaceFileSystemOperationError",
                    format!(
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
                (
                    "WorkspaceFilePathEscapeError",
                    format!(
                        "Workspace file '{relative_path}' resolves outside workspace root '{cwd}': {resolved}"
                    ),
                    None,
                )
            }
            Self::NotFile { resolved } => {
                put("failure", "path_not_file");
                put("resolvedPath", &resolved);
                (
                    "WorkspacePathNotFileError",
                    format!(
                        "Workspace path '{relative_path}' in '{cwd}' is not a file: {resolved}"
                    ),
                    None,
                )
            }
            Self::Binary { resolved } => {
                put("failure", "binary_file");
                put("resolvedPath", &resolved);
                (
                    "WorkspaceBinaryFileError",
                    format!(
                        "Workspace file '{relative_path}' in '{cwd}' is binary and cannot be previewed as text."
                    ),
                    None,
                )
            }
        };
        fields.insert(
            "message".to_owned(),
            format!("Failed to {verb} workspace file '{relative_path}' in '{cwd}'.").into(),
        );
        fields.insert("cause".to_owned(), defect(name, &message, cause));
        Value::Object(fields)
    }
}
