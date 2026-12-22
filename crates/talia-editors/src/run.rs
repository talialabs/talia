//! Running a helper (`--version`, `xdg-mime`, `busctl`, `gdbus`) for a limited
//! time.

use std::process::Stdio;
use std::time::Duration;

use talia_kernel::Env;
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;

/// How long a helper may take before its answer is given up.
const PATIENCE: Duration = Duration::from_secs(2);
/// More than any helper here has to say.
const MOST: u64 = 64 * 1024;

pub(crate) enum Ran {
    /// What it printed, and whether it exited with 0.
    Ended(bool, Vec<u8>),
    /// It could not be started.
    Failed,
    TooSlow,
}

/// Runs `command` to its end, or kills it when it takes too long.
pub(crate) async fn run(env: &Env, mut command: Command) -> Ran {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let ended = async {
        let mut child = command.spawn().ok()?;
        let mut said = Vec::new();
        let stdout = child.stdout.take()?;
        stdout.take(MOST).read_to_end(&mut said).await.ok()?;
        let status = child.wait().await.ok()?;
        Some((status.success(), said))
    };
    tokio::select! {
        biased;
        ended = ended => ended.map_or(Ran::Failed, |(ok, said)| Ran::Ended(ok, said)),
        () = env.clock.sleep(PATIENCE) => Ran::TooSlow,
    }
}
