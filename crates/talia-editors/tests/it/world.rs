//! A machine of a test: a temporary folder with scripts for editors.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use serde_json::Value;
use talia_app::Need;
use talia_editors::{Editors, Host, Platform};
use talia_kernel::Env;
use talia_kernel::testing::CountingUuids;
use talia_prims::{Clock, SystemClock};

pub const WORLDS: &str = include_str!("../upstream/worlds.json");

pub struct World {
    _folder: tempfile::TempDir,
    pub root: String,
    pub host: Host,
}

impl World {
    pub fn new(world: &Value) -> Result<Self> {
        let folder = tempfile::tempdir()?;
        let root = folder.path().canonicalize()?;
        let root = root.to_str().ok_or_else(|| anyhow!("the path"))?.to_owned();
        let files = world["files"].as_object().ok_or_else(|| anyhow!("files"))?;
        for (name, content) in files {
            write(&format!("{root}/{name}"), content.as_str(), &root)?;
        }
        let mut env = vec![
            ("PATH".to_owned(), format!("{root}/bin")),
            ("HOME".to_owned(), format!("{root}/home")),
        ];
        for (name, value) in world["env"].as_object().into_iter().flatten() {
            env.push((name.clone(), value.as_str().unwrap_or_default().to_owned()));
        }
        let platform = match world["platform"].as_str() {
            Some("darwin") => Platform::Mac,
            _ => Platform::Linux,
        };
        let host = Host {
            platform,
            env: env.into_iter().map(|(n, v)| (n.into(), v.into())).collect(),
            home: format!("{root}/home"),
            system_bins: Vec::new(),
            applications: vec![PathBuf::from(format!("{root}/home/Applications"))],
        };
        Ok(Self {
            _folder: folder,
            root,
            host,
        })
    }

    pub fn filled(&self, value: &Value) -> Result<Value> {
        let filled = value.to_string().replace("{root}", &self.root);
        Ok(serde_json::from_str(&filled)?)
    }

    pub fn blanked(&self, value: &Value) -> Result<Value> {
        let blanked = value.to_string().replace(&self.root, "{root}");
        Ok(serde_json::from_str(&blanked)?)
    }

    pub fn editors(&self) -> Arc<Editors> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock::default());
        let env = Env {
            clock,
            uuids: Arc::new(CountingUuids::default()),
        };
        Editors::new(self.host.clone(), Need::ready(Arc::new(env)))
    }
}

/// A script is made executable, and `None` is a folder.
pub fn write(path: &str, content: Option<&str>, root: &str) -> Result<()> {
    let path = PathBuf::from(path);
    let Some(content) = content else {
        std::fs::create_dir_all(path)?;
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, content.replace("{root}", root))?;
    if content.starts_with("#!") {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
