//! The machine and the process environment, as the server finds them.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// Where talia runs. Upstream's Windows and WSL paths are not here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    Mac,
}

#[derive(Clone, Debug)]
pub struct Host {
    pub platform: Platform,
    /// The server's own environment.
    pub env: BTreeMap<OsString, OsString>,
    /// What `~` stands for.
    pub home: String,
    /// Folders searched for an editor that is not on `PATH`.
    pub system_bins: Vec<PathBuf>,
    /// Where macOS keeps applications.
    pub applications: Vec<PathBuf>,
}

impl Host {
    /// This process.
    #[must_use]
    pub fn current() -> Self {
        let home = std::env::home_dir().unwrap_or_default();
        Self {
            platform: match cfg!(target_os = "macos") {
                true => Platform::Mac,
                false => Platform::Linux,
            },
            env: std::env::vars_os().collect(),
            system_bins: ["/usr/local/bin", "/usr/bin", "/snap/bin"]
                .map(PathBuf::from)
                .into(),
            applications: vec![home.join("Applications"), "/Applications".into()],
            home: home.to_string_lossy().into_owned(),
        }
    }

    /// A variable of the environment that has a value.
    pub(crate) fn var(&self, name: &str) -> Option<&str> {
        let value = self.env.get(OsStr::new(name))?.to_str()?;
        (!value.is_empty()).then_some(value)
    }
}
