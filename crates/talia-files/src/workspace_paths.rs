//! `workspace/WorkspacePaths.ts`.

use crate::node_path;

/// A path below a project's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Within {
    pub absolute: String,
    /// From the project's folder, without `.` and `..`.
    pub relative: String,
}

/// `resolveRelativePathWithinRoot`. `None` for an absolute path and for one
/// that is the root or leaves it, as written: links are not followed.
pub(crate) fn within_root(root: &str, path: &str, process_cwd: &str) -> Option<Within> {
    if path.starts_with('/') {
        return None;
    }
    let root = node_path::resolve(process_cwd, root);
    let absolute = node_path::resolve(&root, path);
    let relative = node_path::relative(&root, &absolute);
    if relative.is_empty() || relative == ".." || relative.starts_with("../") {
        return None;
    }
    Some(Within { absolute, relative })
}
