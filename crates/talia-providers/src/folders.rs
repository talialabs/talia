//! What an instance offers in one folder: the commands and skills of that
//! project beside the user's own (`workspaceSnapshots`, `ProviderRegistry.ts`).

use serde_json::{Map, Value, json};
use talia_contracts::DateTimeUtc;
use talia_kernel::FolderCatalog;

/// `MAX_WORKSPACE_SNAPSHOTS_PER_PROVIDER`.
const MOST: usize = 16;
/// `PROVIDER_WORKSPACE_SNAPSHOT_TTL_MS`.
const FRESH_MILLIS: i64 = 5 * 60_000;

/// The folders asked for, the latest last.
#[derive(Default)]
pub struct Folders(Vec<Value>);

impl Folders {
    fn find(&self, cwd: &str) -> Option<&Value> {
        self.0.iter().find(|folder| folder["cwd"] == cwd)
    }

    /// What the last read of a folder found that it offers.
    pub fn offers(&self, cwd: &str) -> Option<Value> {
        let folder = self.find(cwd)?;
        let of = |key: &str| folder[key].clone();
        Some(json!([of("skills"), of("models"), of("slashCommands")]))
    }

    /// Whether the folder was scanned to the end and not long ago. `fallback`
    /// is what is scanned in its place while it is gone.
    pub fn is_current(&self, cwd: &str, fallback: Option<&str>, now: i64) -> bool {
        // A folder that is back is scanned at once.
        let scanned = self.find(cwd).filter(|folder| {
            folder["fallbackCwd"].is_null() || folder["fallbackCwd"].as_str() == fallback
        });
        scanned.is_some_and(|folder| {
            let checked = folder["checkedAt"]
                .as_str()
                .and_then(|at| DateTimeUtc::parse(at).ok());
            folder["slashCommandsPending"] != true
                && folder["modelsPending"] != true
                && checked.is_some_and(|at| now - at.epoch_millis() < FRESH_MILLIS)
        })
    }

    /// Whether what is known of the folder was read in another one than
    /// `fallback`, which stood in for it.
    pub fn read_instead(&self, cwd: &str, fallback: Option<&str>) -> bool {
        let read = self.find(cwd).map(|folder| &folder["fallbackCwd"]);
        read.is_some_and(|read| !read.is_null() && read.as_str() != fallback)
    }

    pub fn forget(&mut self, cwd: &str) {
        self.0.retain(|folder| folder["cwd"] != cwd);
    }

    /// The machine's models are others now: every folder is scanned again.
    pub fn expire(&mut self) {
        for folder in &mut self.0 {
            folder["modelsPending"] = true.into();
        }
    }

    /// `upsertProviderWorkspaceSnapshot`. `started` is when the scan began.
    pub fn insert(&mut self, cwd: &str, fallback: Option<&str>, scan: FolderCatalog, started: i64) {
        // A scan of another directory has nothing a pending one may keep.
        let previous = self
            .find(cwd)
            .filter(|folder| folder["fallbackCwd"].as_str() == fallback);
        let known = previous
            .filter(|_| scan.pending)
            .map(|folder| folder["slashCommands"].clone());
        let models = if scan.models_pending {
            let known = previous.map(|folder| folder["models"].clone());
            known.filter(|models| !models.is_null())
        } else {
            scan.models
        };
        let mut folder = json!({
            "cwd": cwd,
            "checkedAt": crate::iso(started),
            "slashCommands": known.unwrap_or(scan.slash_commands),
            "skills": scan.skills,
        });
        if let Some(fallback) = fallback {
            folder["fallbackCwd"] = fallback.into();
        }
        if scan.pending {
            folder["slashCommandsPending"] = true.into();
        }
        if let Some(models) = models {
            folder["models"] = models;
        }
        if scan.models_pending {
            folder["modelsPending"] = true.into();
        }
        self.forget(cwd);
        self.0.push(folder);
        let surplus = self.0.len().saturating_sub(MOST);
        self.0.drain(..surplus);
    }

    /// Writes the folders into the instance's snapshot, if there are any.
    pub fn add_to(&self, snapshot: &mut Map<String, Value>) -> bool {
        if self.0.is_empty() {
            return false;
        }
        snapshot.insert("workspaceSnapshots".to_owned(), self.0.clone().into());
        true
    }
}
