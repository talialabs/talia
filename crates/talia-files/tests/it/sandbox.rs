//! A temporary folder laid out as the recorder's: the files of a
//! tests/upstream/trees/*.json, a home, the server's state folder and the
//! project the server was started in.

use std::fs::{self, File, Permissions};
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use talia_app::{Need, ServerOptions};
use talia_files::Files;

#[derive(Deserialize)]
pub struct Entry {
    path: String,
    #[serde(default)]
    dir: bool,
    link: Option<String>,
    #[serde(default)]
    fifo: bool,
    base64: Option<String>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    repeat: String,
    #[serde(default)]
    times: usize,
    #[serde(default)]
    suffix: String,
    mtime: Option<u64>,
    mode: Option<u32>,
}

pub struct Sandbox {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    /// Folders and files whose permissions the tree took away.
    locked: Vec<PathBuf>,
}

impl Sandbox {
    pub fn new(tree: &str) -> Self {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let root = fs::canonicalize(dir.path()).expect("its real path");
        for folder in ["home", "base/userdata", "project"] {
            fs::create_dir_all(root.join(folder)).expect("a folder");
        }
        let entries: Vec<Entry> = serde_json::from_str(tree).expect("a tree");
        let mut locked = Vec::new();
        for entry in entries {
            make(&root, &entry);
            if entry.mode.is_some() {
                locked.push(root.join(&entry.path));
            }
        }
        Self {
            _dir: dir,
            root,
            locked,
        }
    }

    pub fn root_text(&self) -> &str {
        self.root.to_str().expect("a UTF-8 temporary folder")
    }

    /// The feature's service over this folder.
    pub fn files(&self) -> Arc<Files> {
        let options = ServerOptions {
            host: None,
            port: 0,
            base_dir: self.root.join("base"),
            state_dir: self.root.join("base/userdata"),
            cwd: self.root.join("project"),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        };
        Files::new(
            Need::ready(Arc::new(talia_kernel::testing::env())),
            Need::ready(Arc::new(options)),
            format!("{}/home", self.root_text()),
            format!("{}/project", self.root_text()),
        )
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        for path in &self.locked {
            let _ = fs::set_permissions(path, Permissions::from_mode(0o755));
        }
    }
}

fn make(root: &Path, entry: &Entry) {
    let path = root.join(&entry.path);
    if entry.dir {
        fs::create_dir_all(&path).expect("a folder");
    } else {
        fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        if let Some(target) = &entry.link {
            symlink(target, &path).expect("a link");
            return;
        }
        if entry.fifo {
            let made = Command::new("mkfifo").arg(&path).status().expect("mkfifo");
            assert!(made.success(), "mkfifo failed");
            return;
        }
        let contents = match &entry.base64 {
            Some(encoded) => STANDARD.decode(encoded).expect("base64"),
            None => format!(
                "{}{}{}",
                entry.text,
                entry.repeat.repeat(entry.times),
                entry.suffix
            )
            .into_bytes(),
        };
        let mut file = File::create(&path).expect("a file");
        file.write_all(&contents).expect("its contents");
        if let Some(seconds) = entry.mtime {
            file.set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
                .expect("its time");
        }
    }
    if let Some(mode) = entry.mode {
        fs::set_permissions(&path, Permissions::from_mode(mode)).expect("its mode");
    }
}
