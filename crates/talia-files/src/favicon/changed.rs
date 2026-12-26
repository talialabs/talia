//! When a project's icon file last changed, which upstream does not say: of the same project on
//! several machines the native app shows the icon of the newest file everywhere, also where the
//! checkout is old.
//!
//! - A committed file has the time of the last commit that touched it.
//! - One that was changed here since, or was not committed yet, has the file's own time.
//! - Where a shallow clone ends, its oldest commit seems to have made every file. That time is
//!   later than the change, and still right to compare by: the clone has the file as it was then.
//! - Nothing is said where it could only be wrong: of a file that git ignores (it was built or
//!   copied here) and outside a repository.

use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use talia_git::{Done, Invoke};

use crate::git::Git;
use crate::search::blocking;

/// The answer with the icon waits for this, for each of two commands. A history that takes longer has no time.
const PATIENCE: Duration = Duration::from_secs(3);

/// Milliseconds since the epoch, never after `now`: a clock that is wrong wins no comparison for
/// ever. `file` is the real path, so that git looks in the repository the file is in, which can be
/// a submodule.
pub(super) async fn changed_at(git: &Git, file: &str, now: i64) -> Option<i64> {
    let path = Path::new(file);
    let folder = path.parent()?;
    let only = format!(":(literal){}", path.file_name()?.to_str()?);
    let run = async |args: &[&str]| -> Option<Done> {
        // A partial clone would get what is missing over the network.
        let invoke = Invoke::new("ProjectFaviconResolver.changedAt", folder, args)
            .var("GIT_NO_LAZY_FETCH", "1")
            // Nobody asked for this: a commit in the checkout must not find its index locked.
            .var("GIT_OPTIONAL_LOCKS", "0")
            .timeout(PATIENCE);
        git.attempt(invoke).await
    };
    let all = "--untracked-files=all";
    let status = run(&["status", "--porcelain", "-z", all, "--ignored", "--", &only]).await?;
    if status.stdout.starts_with("!!") {
        return None;
    }
    if !status.stdout.is_empty() {
        let path = path.to_owned();
        let written = blocking(move || std::fs::metadata(path).and_then(|info| info.modified()));
        let since = written.await.ok()?.duration_since(UNIX_EPOCH).ok()?;
        return Some(i64::try_from(since.as_millis()).ok()?.min(now));
    }
    let args = [
        "log",
        "-1",
        "--no-show-signature",
        "--format=%ct",
        "--",
        &only,
    ];
    let seconds: i64 = run(&args).await?.stdout.trim().parse().ok()?;
    Some(seconds.saturating_mul(1000).min(now))
}
