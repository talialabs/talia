//! The projects a user has worked in with a coding agent before
//! (`project/AgentSessionScanner.ts` `scan`): the welcome page's "Find my
//! projects". The sessions Claude, Codex and Pi keep under the user's home say
//! which folders those are. Everything here blocks.

mod cwd;
mod folders;
mod homes;
pub(crate) mod import;
pub(crate) mod list;
mod transcripts;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use talia_app::{RpcError, Want};
use talia_contracts::{
    ProjectId, ServerSettingsFullWireProviderInstances, TrimmedNonEmptyString, lit,
};
use talia_contracts_rpc::{
    AgentSessionProjectCandidate, AgentSessionProjectGit, AgentSessionScanError,
    AgentSessionScanErrorOperation, AgentSessionScanResult, AgentSessionSource,
};
use talia_kernel::SettingsReader;
use talia_prims::collate::locale_compare;
use talia_prims::{DateTimeUtc, js};

use crate::paths::{expand_home, resolve};
use crate::rows;
use crate::service::Projects;
use folders::{Excluded, Outside, Project};
use transcripts::{Limits, Transcript};

/// Where the scan looks.
pub(crate) struct Places {
    pub home: String,
    /// The server's own data, whose folders are nobody's project.
    pub base_dir: PathBuf,
    pub env: Arc<BTreeMap<OsString, OsString>>,
}

/// A project the server has.
pub(crate) struct Known {
    pub id: ProjectId,
    pub root: String,
}

/// Every folder with sessions in it, by what identifies the folder.
#[derive(Default)]
struct Merged(Vec<(String, Entry)>);

struct Entry {
    path: String,
    sources: Vec<AgentSessionSource>,
    threads: usize,
    last_active: i64,
    git: Option<AgentSessionProjectGit>,
    sessions: Vec<Listed>,
}

/// One session file, and whose it is.
struct Listed {
    source: AgentSessionSource,
    instance: String,
    /// The account's sessions folder.
    home: String,
    file: Transcript,
}

impl Merged {
    fn add(&mut self, project: &Project, group: transcripts::Group) {
        let sessions = group.transcripts.into_iter().map(|file| Listed {
            source: group.source,
            instance: group.instance.clone(),
            home: group.home.clone(),
            file,
        });
        let Some((_, entry)) = self.0.iter_mut().find(|(key, _)| *key == project.key) else {
            let entry = Entry {
                sessions: sessions.collect(),
                path: project.path.clone(),
                sources: vec![group.source],
                threads: group.threads,
                last_active: group.last_active,
                git: project.git.clone(),
            };
            self.0.push((project.key.clone(), entry));
            return;
        };
        if js::trim(&entry.path) != entry.path {
            entry.path.clone_from(&project.path);
        }
        if !entry.sources.contains(&group.source) {
            entry.sources.push(group.source);
        }
        entry.sessions.extend(sessions);
        entry.threads += group.threads;
        entry.last_active = entry.last_active.max(group.last_active);
    }
}

/// `path.basename(path) || path`.
fn title(path: &str) -> &str {
    path.rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(path)
}

fn candidate(
    key: &str,
    entry: &Entry,
    known: &[(String, &Known)],
) -> Option<AgentSessionProjectCandidate> {
    // A project's folder is trimmed on the wire: a folder whose name ends in a
    // space can only be a project that is there already.
    let sendable = js::trim(&entry.path) == entry.path;
    let of = |wanted: &str| known.iter().rev().find(|(key, _)| key == wanted);
    let project = sendable
        .then(|| of(&folders::comparable(&entry.path)))
        .flatten()
        .or_else(|| of(key))
        .map(|(_, project)| *project);
    if !sendable && project.is_none() {
        return None;
    }
    let path = project.map_or(entry.path.as_str(), |project| project.root.as_str());
    Some(AgentSessionProjectCandidate {
        title: TrimmedNonEmptyString::new(js::trim(title(path))).ok()?,
        path: TrimmedNonEmptyString::new(path).ok()?,
        project_id: project.map(|project| Some(project.id.clone())),
        sources: entry.sources.clone(),
        thread_count: entry.threads as u64,
        last_active_at: DateTimeUtc::from_millis(entry.last_active).map(DateTimeUtc::format_iso),
        already_imported: project.is_some(),
        git: Some(entry.git.clone()),
    })
}

/// What the histories on the machine say.
#[derive(Default)]
struct Gathered {
    folders: Merged,
    /// Session files whose folder is gone.
    gone: usize,
    /// Session files of no project: in the home itself, a temporary folder.
    no_project: usize,
    truncated: bool,
}

fn gather(
    places: &Places,
    accounts: &ServerSettingsFullWireProviderInstances,
    limits: Limits,
) -> Gathered {
    let excluded = Excluded::new(places);
    let mut gathered = Gathered::default();
    let mut groups = Vec::new();
    for source in [
        AgentSessionSource::ClaudeAgent,
        AgentSessionSource::Codex,
        AgentSessionSource::Pi,
    ] {
        let homes = homes::of(places, accounts, source);
        let found = transcripts::collect(source, &homes, &excluded, limits);
        gathered.truncated |= found.truncated;
        groups.extend(found.groups);
    }

    let mut projects = BTreeMap::new();
    for group in groups {
        let path = expand_home(&group.cwd, &places.home);
        if !path.starts_with('/') {
            continue;
        }
        let path = resolve("/", &path);
        let project = projects
            .entry(path)
            .or_insert_with_key(|path| folders::project_of(path, &excluded));
        match project {
            Ok(project) => gathered.folders.add(project, group),
            Err(Outside::Gone) => gathered.gone += group.threads,
            Err(Outside::NoProject) => gathered.no_project += group.threads,
            Err(Outside::OtherServer) => {}
        }
    }
    gathered
}

/// The projects, the one used last first.
pub(crate) fn scan(
    places: &Places,
    accounts: &ServerSettingsFullWireProviderInstances,
    known: &[Known],
    now: String,
) -> AgentSessionScanResult {
    let gathered = gather(places, accounts, Limits::UPSTREAM);
    let known = by_folder(known, places);
    let mut candidates: Vec<_> = { gathered.folders.0.into_iter() }
        .filter_map(|(key, entry)| candidate(&key, &entry, &known))
        .collect();
    candidates.sort_by(|left, right| {
        right
            .last_active_at
            .cmp(&left.last_active_at)
            .then_with(|| locale_compare(left.path.as_str(), right.path.as_str()))
    });
    AgentSessionScanResult {
        candidates,
        scanned_at: now,
        truncated: gathered.truncated.then_some(Some(true)),
    }
}

/// The projects by what identifies their folder.
fn by_folder<'a>(known: &'a [Known], places: &Places) -> Vec<(String, &'a Known)> {
    // A project's folder can be another symlink to the same place.
    known
        .iter()
        .flat_map(|project| {
            let root = resolve("/", &expand_home(&project.root, &places.home));
            [
                (folders::comparable(&root), project),
                (folders::identity(&root), project),
            ]
        })
        .collect()
}

/// The projects the server has.
async fn known(projects: &Projects) -> Result<Vec<Known>, RpcError> {
    let rows = projects.store().read(rows::active).await.map_err(|error| {
        let failure = AgentSessionScanError {
            tag: lit::AgentSessionScanError,
            operation: AgentSessionScanErrorOperation::ReadProjects,
            cause: serde_json::json!({ "name": "Error", "message": error.to_string() }),
        };
        serde_json::to_value(failure).map_or_else(|error| die(&error), RpcError::Fail)
    })?;
    let known = rows.into_iter().filter_map(|row| {
        Some(Known {
            id: ProjectId::new(row.project_id).ok()?,
            root: row.workspace_root,
        })
    });
    Ok(known.collect())
}

fn accounts(settings: &Want<dyn SettingsReader>) -> ServerSettingsFullWireProviderInstances {
    settings.get().map_or_else(Default::default, |settings| {
        settings.current().provider_instances.clone()
    })
}

/// `agentSessions.scan`.
pub(crate) async fn answer(
    projects: Arc<Projects>,
    settings: Want<dyn SettingsReader>,
) -> Result<Value, RpcError> {
    let known = known(&projects).await?;
    let accounts = accounts(&settings);
    let (places, now) = projects.places();
    let found = tokio::task::spawn_blocking(move || scan(&places, &accounts, &known, now))
        .await
        .map_err(|error| die(&error))?;
    serde_json::to_value(found).map_err(|error| die(&error))
}

fn die(error: &dyn std::error::Error) -> RpcError {
    RpcError::Die(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};

    use anyhow::{Context as _, Result};
    use serde_json::Map;
    use talia_store::rusqlite::Connection;

    use super::*;

    /// The folders of `upstream/sessions.mjs`, which plants them the same way.
    fn plant(root: &Path, tree: &Map<String, Value>) -> Result<()> {
        let entries = |kind: &str| {
            tree.get(kind)
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
        };
        for (name, _) in entries("folders") {
            fs::create_dir_all(root.join(name))?;
        }
        for (kind, compressed) in [("files", false), ("compressed", true)] {
            for (name, text) in entries(kind) {
                let path = root.join(name);
                fs::create_dir_all(path.parent().context("no folder")?)?;
                let text = text.as_str().context("no text")?.as_bytes();
                match compressed {
                    true => fs::write(&path, zstd::encode_all(text, 3)?)?,
                    false => fs::write(&path, text)?,
                }
            }
        }
        for (name, target) in entries("links") {
            std::os::unix::fs::symlink(target.as_str().context("no target")?, root.join(name))?;
        }
        for (name, script) in entries("databases") {
            Connection::open(root.join(name))?.execute_batch(script.as_str().context("no sql")?)?;
        }
        for (name, millis) in entries("times") {
            // Half a millisecond on: what is cut off must not be rounded.
            let millis = Duration::from_millis(millis.as_u64().context("no time")?);
            let time = UNIX_EPOCH + millis + Duration::from_micros(500);
            File::open(root.join(name))?.set_modified(time)?;
        }
        Ok(())
    }

    #[test]
    fn projects_are_the_ones_upstream_finds() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let root = folder.path().canonicalize()?;
        let text = include_str!("../../tests/fixtures/sessions.json")
            .replace("{root}", &root.to_string_lossy())
            .replace("{20 kB}", &"x".repeat(20_000))
            .replace("{2 MB}", &"x".repeat(2_000_000));
        let recorded: Value = serde_json::from_str(&text)?;
        let accounts = serde_json::from_value(recorded["accounts"].clone())?;
        let known = recorded["projects"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(id, root)| {
                Ok(Known {
                    id: ProjectId::new(id.as_str())?,
                    root: root.as_str().context("no root")?.to_owned(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let places = Places {
            home: root.join("home").to_string_lossy().into_owned(),
            base_dir: root.join("base"),
            env: Arc::new(BTreeMap::from([(
                "TMPDIR".into(),
                root.join("tmp").into_os_string(),
            )])),
        };
        for step in recorded["steps"].as_array().context("no steps")? {
            plant(&root, step["tree"].as_object().context("no tree")?)?;
            let found = scan(&places, &accounts, &known, "now".to_owned());
            assert_eq!(
                serde_json::to_value(found)?,
                step["answer"],
                "{}",
                step["name"]
            );
        }
        Ok(())
    }
}
