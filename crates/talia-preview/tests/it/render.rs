//! The browsers that run MCP apps for a viewer, as the tests see them.

use std::path::PathBuf;

use crate::support::PATIENCE;

/// The drawing browsers of this test's process: their pids and folders.
pub(crate) fn drawing() -> Vec<(u32, PathBuf)> {
    let marker = format!("talia-html-preview-{}-", std::process::id());
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    processes
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let line = std::fs::read(entry.path().join("cmdline")).ok()?;
            let line = String::from_utf8_lossy(&line);
            let profile = line
                .split('\0')
                .find_map(|argument| argument.strip_prefix("--user-data-dir="))?;
            profile
                .contains(&marker)
                .then(|| (pid, PathBuf::from(profile)))
        })
        .collect()
}

/// Waits, in real time, until `done`.
pub(crate) async fn until(what: &str, mut done: impl FnMut() -> bool) -> anyhow::Result<()> {
    tokio::time::timeout(PATIENCE, async {
        while !done() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("still waiting for {what}"))
}
