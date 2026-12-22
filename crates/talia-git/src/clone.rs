//! `git clone` for a project, with what it prints as it goes
//! (`SourceControlRepositoryService.runClone`).

use std::path::Path;
use std::time::Duration;

use crate::core::{Exec, Lines};
use crate::driver::GitDriver;
use crate::error::Result;
use crate::process::Env;

/// Git's progress can be huge; only its last lines are ever read.
const MAX_OUTPUT_BYTES: usize = 256 * 1024;

impl GitDriver {
    /// Runs `git clone --progress -- <url> <name>` in `parent`, handing every
    /// line git writes to stderr to `on_line`, a bare carriage return ending one
    /// too. `name` may name a folder below `parent`. Without a `timeout` it is
    /// ended only by [`with_cancel`](Self::with_cancel).
    ///
    /// The exit code is the answer: a failed clone is no error here.
    pub async fn clone_repository(
        &self,
        parent: &Path,
        url: &str,
        name: &str,
        env: &Env,
        timeout: Option<Duration>,
        on_line: &mut (dyn FnMut(&str) + Send),
    ) -> Result<i32> {
        let mut lines = Lines::new(|line: &str| on_line(line));
        let code = {
            let mut ignored = |_: &[u8]| {};
            let mut said = |chunk: &[u8]| lines.push(chunk);
            let mut exec = Exec::new(
                "SourceControlRepositoryService.cloneRepository",
                parent,
                ["clone", "--progress", "--", url, name],
            )
            .env(env)
            .allow_failure()
            .max_output(MAX_OUTPUT_BYTES)
            .cut()
            .hearing(&mut ignored, &mut said);
            exec.timeout = timeout;
            self.run_git(exec).await?.exit_code
        };
        lines.finish();
        Ok(code)
    }
}
