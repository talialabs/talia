//! What the installed git can do (`gitAtLeast`).

use std::path::Path;

use tokio::sync::OnceCell;

use crate::core::Exec;
use crate::driver::GitDriver;
use crate::error::Result;

#[derive(Debug, Default)]
pub(crate) struct GitVersion(OnceCell<String>);

fn at_least(output: &str, minor: u32) -> bool {
    let Some(rest) = output.strip_prefix("git version ") else {
        return false;
    };
    let mut numbers = rest.split('.');
    let mut number = || {
        let part = numbers.next()?;
        let end = part.find(|c: char| !c.is_ascii_digit());
        part[..end.unwrap_or(part.len())].parse::<u32>().ok()
    };
    match (number(), number()) {
        (Some(major), Some(found)) => major > 2 || (major == 2 && found >= minor),
        _ => false,
    }
}

impl GitDriver {
    /// Whether git is 2.`minor` or newer; `false` when it cannot say.
    pub(crate) async fn git_at_least(&self, cwd: &Path, minor: u32) -> Result<bool> {
        let version = self.version.0.get_or_try_init(async || {
            let exec = Exec::new("GitVcsDriver.version", cwd, ["version"]);
            self.stdout(exec).await
        });
        match version.await {
            Ok(output) => Ok(at_least(output, minor)),
            Err(error) if error.is_cancelled() => Err(error),
            Err(_) => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::at_least;

    #[test]
    fn versions() {
        assert!(at_least("git version 2.45.0\n", 45));
        assert!(at_least("git version 3.0\n", 45));
        assert!(!at_least("git version 2.43.0\n", 45));
        assert!(!at_least("not git", 1));
    }
}
