//! `agentSessions.list`, talia's own: every session that Claude, Codex and Pi
//! have on the machine, by project, for a person to choose from. Which folders
//! those are is decided as the scan decides it; only its limits do not hold
//! here.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{RpcError, Want};
use talia_contracts::ServerSettingsFullWireProviderInstances;
use talia_contracts_rpc::AgentSessionSource as Source;
use talia_kernel::{ImportedWork, SettingsReader};
use talia_prims::DateTimeUtc;
use talia_prims::collate::locale_compare;

use super::import::select::codex_names;
use super::import::{Held, opening};
use super::transcripts::{Limits, codex_thread};
use super::{Known, Listed, Places, accounts, by_folder, candidate, die, gather, known};
use crate::service::Projects;

/// What the list needs of the rest of the server.
#[derive(Clone)]
pub(crate) struct Ports {
    pub projects: Arc<Projects>,
    pub settings: Want<dyn SettingsReader>,
    pub imported: Want<dyn ImportedWork>,
}

fn time(millis: i64) -> Option<String> {
    DateTimeUtc::from_millis(millis).map(DateTimeUtc::format_iso)
}

/// The names Codex has for its threads, by its home.
type Names = BTreeMap<String, std::collections::HashMap<String, String>>;

/// `None` for one in which nothing was said.
fn session(one: &Listed, held: &Held, names: &mut Names) -> Option<Value> {
    let path = one.file.path.to_str()?;
    let metadata = fs::metadata(path).ok()?;
    // As the thread that holds it names it.
    let native = match one.source {
        Source::ClaudeAgent => one.file.path.file_stem()?.to_str()?.to_owned(),
        Source::Codex => codex_thread(&one.file.path).unwrap_or_else(|| path.to_owned()),
        Source::Pi => path.to_owned(),
    };
    let mut opening = opening::of(one.source, path)?;
    if one.source == Source::Codex {
        let names = names
            .entry(one.home.clone())
            .or_insert_with(|| codex_names(&one.home));
        opening.title = names.get(&native).cloned();
    }
    let title = opening.title.as_ref().or(opening.first.as_ref());
    Some(json!({
        "id": path,
        "source": one.source,
        "providerInstanceId": one.instance,
        "title": title,
        "firstMessage": opening.first,
        "lastActiveAt": time(one.file.modified),
        "bytes": metadata.len(),
        "state": held.state(&native, path, &metadata).name(),
    }))
}

fn list(
    places: &Places,
    accounts: &ServerSettingsFullWireProviderInstances,
    known: &[Known],
    held: &Held,
    now: &str,
) -> Result<Value, RpcError> {
    let gathered = gather(places, accounts, Limits::ALL);
    let known = by_folder(known, places);
    let mut names = Names::new();
    let mut projects = Vec::new();
    for (key, mut entry) in gathered.folders.0 {
        let Some(project) = candidate(&key, &entry, &known) else {
            continue;
        };
        // On a tie the later path: a rewound rollout sorts after its original.
        entry.sessions.sort_by(|left, right| {
            (right.file.modified, &right.file.path).cmp(&(left.file.modified, &left.file.path))
        });
        // The older files of a rewound Codex thread come with its newest.
        let mut seen = HashSet::new();
        let sessions: Vec<Value> = { entry.sessions.iter() }
            .filter(|one| match one.source {
                Source::Codex => codex_thread(&one.file.path)
                    .is_none_or(|thread| seen.insert((one.instance.clone(), thread))),
                Source::ClaudeAgent | Source::Pi => true,
            })
            .filter_map(|one| session(one, held, &mut names))
            .collect();
        if sessions.is_empty() {
            continue;
        }
        let project = serde_json::to_value(project).map_err(|error| die(&error))?;
        projects.push(json!({
            "path": project["path"],
            "title": project["title"],
            "projectId": project["projectId"],
            "git": project["git"],
            "sessions": sessions,
        }));
    }
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    projects.sort_by(|left, right| {
        let at = |one: &Value| text(&one["sessions"][0]["lastActiveAt"]);
        { at(right).cmp(&at(left)) }
            .then_with(|| locale_compare(&text(&left["path"]), &text(&right["path"])))
    });
    Ok(json!({
        "projects": projects,
        "folderGone": gathered.gone,
        "noProject": gathered.no_project,
        "truncated": gathered.truncated,
        "scannedAt": now,
    }))
}

/// `agentSessions.list`.
pub(crate) async fn answer(ports: Ports) -> Result<Value, RpcError> {
    let known = known(&ports.projects).await?;
    let accounts = accounts(&ports.settings);
    let held = ports.projects.store().read(Held::read).await;
    let held = held.map_err(|error| die(&error))?;
    let (places, now) = ports.projects.places();
    let imported = ports.imported.clone();
    let listed = tokio::task::spawn_blocking(move || {
        let elsewhere = match imported.get() {
            Some(other) => other.sessions_elsewhere(),
            None => HashSet::new(),
        };
        list(&places, &accounts, &known, &held.beside(elsewhere), &now)
    });
    listed.await.map_err(|error| die(&error))?
}
