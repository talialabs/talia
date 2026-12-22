//! Ending what a sign-in has started.

use std::time::Duration;

use talia_claude_cli::transport::ProcessControl;
use talia_prims::Clock;

/// What a CLI gets to end by itself.
const KILL_AFTER: Duration = Duration::from_secs(3);

/// Ends a CLI and all it started.
pub(crate) async fn stop(clock: &dyn Clock, cli: &dyn ProcessControl) {
    cli.terminate();
    let exited = tokio::select! {
        _ = cli.wait() => true,
        () = clock.sleep(KILL_AFTER) => false,
    };
    if !exited {
        cli.kill();
        cli.wait().await;
    }
}
