use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use talia_git::{Env, GitDriver, GitSettings};
use talia_prims::UuidSource;

/// Ids that differ between all drivers of one process: scratch folders are
/// named by one, and tests run side by side under `cargo test`.
#[derive(Debug, Default)]
pub struct Counter(());

impl UuidSource for Counter {
    fn v4(&self) -> String {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        format!("test-{}", NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn v7(&self) -> String {
        self.v4()
    }
}

/// An environment that reads nothing of the user's: a temporary `HOME`, no
/// system config, fixed identity and dates.
pub fn env(home: &Path) -> Env {
    let mut env = Env::new();
    let mut set = |key: &str, value: &str| {
        env.insert(key.into(), value.into());
    };
    set(
        "PATH",
        &std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
    );
    set("HOME", &home.to_string_lossy());
    set("XDG_CONFIG_HOME", &home.join(".config").to_string_lossy());
    set("GIT_CONFIG_NOSYSTEM", "1");
    set("GIT_AUTHOR_DATE", "1700000000 +0000");
    set("GIT_COMMITTER_DATE", "1700000000 +0000");
    env
}

pub fn driver(env: Env) -> GitDriver {
    GitDriver::new(GitSettings::new(env), Arc::new(Counter::default()))
}
