//! The engine and libgit2 read the user's git settings from `HOME`, so a
//! search runs in a copy of the test process that has an empty one.

use std::process::Command;

const INNER: &str = "TALIA_FILES_EMPTY_HOME";

/// Runs `body` on a runtime, in a process whose `HOME` is empty. `test` is the
/// calling test's name as the test binary knows it.
pub fn in_empty_home(test: &str, body: impl Future<Output = ()>) {
    if std::env::var_os(INNER).is_some() {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("a runtime")
            .block_on(body);
        return;
    }
    let home = tempfile::tempdir().expect("a temporary home");
    let done = Command::new(std::env::current_exe().expect("this test binary"))
        .args([test, "--exact", "--nocapture"])
        .env(INNER, "1")
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        // As a server started without a locale, whatever the machine's is.
        .env("LC_ALL", "C")
        .output()
        .expect("the test again");
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&done.stdout),
        String::from_utf8_lossy(&done.stderr)
    );
    // A name that matches no test passes without running anything.
    assert!(
        done.status.success() && output.contains("1 passed"),
        "{output}"
    );
}
