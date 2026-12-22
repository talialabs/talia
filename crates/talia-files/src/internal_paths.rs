//! `auth/serverInternalPaths.ts`: the server's own state files, which file
//! reads do not serve.

use crate::errno::native_realpath;
use crate::host::is_within;
use crate::node_path;

/// Where the server keeps its state, and what a relative path is resolved
/// against.
#[derive(Debug, Clone)]
pub(crate) struct Internal {
    pub state_dir: String,
    pub process_cwd: String,
}

impl Internal {
    fn real(&self, path: &str) -> String {
        native_realpath(path).unwrap_or_else(|_| node_path::resolve(&self.process_cwd, path))
    }

    /// Blocks.
    pub(crate) fn holds(&self, path: &str) -> bool {
        let file = self.real(path);
        let state = self.real(&self.state_dir);
        let secrets = self.real(&node_path::join(&self.state_dir, "secrets"));
        is_within(&file, &secrets)
            || (node_path::dirname(&file) == state
                && node_path::basename(&file).contains(".sqlite"))
            || is_within(&file, "/dev/fd")
    }
}
