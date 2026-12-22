//! Repository identities in the stream (`ShellStream.ts`): a snapshot holds
//! what is known, and a frame of projects alone follows for what a client
//! still has to hear.

use serde_json::{Map, Value};

use crate::{ReadError, SCHEMA_VERSION, identities_digest};

fn root(project: &Value) -> &str {
    project["workspaceRoot"].as_str().unwrap_or_default()
}

/// A snapshot of nothing but these projects.
pub(crate) fn projects_only(sequence: i64, projects: Vec<Value>) -> Map<String, Value> {
    let mut body = Map::new();
    body.insert("schemaVersion".to_owned(), SCHEMA_VERSION.into());
    body.insert("snapshotSequence".to_owned(), sequence.into());
    body.insert("projects".to_owned(), projects.into());
    body.insert("threads".to_owned(), Value::Array(Vec::new()));
    body.insert("archivedThreads".to_owned(), Value::Array(Vec::new()));
    body
}

/// `snapshot` with the projects of `roots` only, and no threads.
pub(crate) fn frame(mut snapshot: Map<String, Value>, roots: &[String]) -> Map<String, Value> {
    if let Some(Value::Array(projects)) = snapshot.get_mut("projects") {
        projects.retain(|project| roots.iter().any(|wanted| wanted == root(project)));
    }
    for threads in ["threads", "archivedThreads"] {
        snapshot.insert(threads.to_owned(), Value::Array(Vec::new()));
    }
    snapshot
}

/// Of the roots looked up, those a snapshot does not settle: a client keeps a
/// cached identity over an absent one (`shellStreamItemsFromInitialSnapshot`).
pub(crate) fn to_confirm(snapshot: &Map<String, Value>, resolved: &[String]) -> Vec<String> {
    let projects = snapshot.get("projects").and_then(Value::as_array);
    let projects = projects.map_or(&[][..], Vec::as_slice);
    resolved
        .iter()
        .filter(|wanted| {
            let mut with = projects.iter().filter(|p| root(p) == wanted.as_str());
            let settled = with
                .next()
                .is_some_and(|first| !first["repositoryIdentity"].is_null())
                && with.all(|project| !project["repositoryIdentity"].is_null());
            !settled
        })
        .cloned()
        .collect()
}

/// The roots a resume sends (`resumeIdentityRoots`): all that were looked up,
/// or, for a client that names these identities as its own, those without one.
pub(crate) fn for_resume(
    projects: &[Value],
    resolved: Vec<String>,
    known: Option<&str>,
) -> Result<Vec<String>, ReadError> {
    if known != Some(identities_digest(projects)?.as_str()) {
        return Ok(resolved);
    }
    Ok(resolved
        .into_iter()
        .filter(|wanted| {
            projects
                .iter()
                .any(|p| root(p) == wanted && p["repositoryIdentity"].is_null())
        })
        .collect())
}
