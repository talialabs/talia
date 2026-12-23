//! Archived threads: seeing, searching, unarchiving and deleting them: the requests, and what their
//! answers mean. After the web app's `ArchivedThreadsPanel.tsx`.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::Call;
use crate::find;
use crate::shell::{ThreadRow, row};
use crate::wire::{Project, ShellSnapshot};

/// The archived threads, asked whole: they are not in the list's stream.
#[must_use]
pub fn snapshot() -> Call {
    Call::read("orchestration.getArchivedShellSnapshot", json!({}))
}

/// One archived thread.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// As the list would draw it, which deleting needs.
    pub row: Arc<ThreadRow>,
    /// The server's words for when it was archived, else made.
    pub archived_at: String,
    pub created_at: String,
    /// Where the server counts them.
    pub messages: Option<u64>,
    /// The thread this one is deleted with: its parent, where it is a side chat or a subagent.
    pub goes_with: Option<String>,
}

/// The archived threads of one project.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub project: String,
    pub title: String,
    /// The part of the project's folder that a search matches.
    path: String,
    /// The newest archived first.
    pub threads: Vec<Entry>,
}

/// The server's answer as the page lists it: by project, in the order the server names them, each
/// with the newest archived first. A thread whose project the server does not name is left out.
///
/// # Errors
///
/// When the answer is not a snapshot.
pub fn read(answer: &Value) -> Result<Vec<Group>, serde_json::Error> {
    let snapshot = ShellSnapshot::deserialize(answer)?;
    let projects: Vec<Arc<Project>> = snapshot.projects.into_iter().map(Arc::new).collect();
    let counts: HashMap<&str, u64> = { answer["threads"].as_array().into_iter().flatten() }
        .filter_map(|thread| Some((thread["id"].as_str()?, thread["messageCount"].as_u64()?)))
        .collect();
    let groups = projects.iter().map(|project| {
        let mut threads: Vec<Entry> = { snapshot.threads.iter() }
            .filter(|thread| thread.project_id == project.id)
            .map(|thread| Entry {
                row: Arc::new(row(thread, &projects)),
                archived_at: { thread.archived_at.clone() }
                    .unwrap_or_else(|| thread.created_at.clone()),
                created_at: thread.created_at.clone(),
                messages: counts.get(thread.id.as_str()).copied(),
                goes_with: { thread.lineage.parent_thread_id.clone() }.filter(|_| {
                    thread.lineage.side_chat == Some(true)
                        || thread.lineage.relationship_to_parent.as_deref() == Some("subagent")
                }),
            })
            .collect();
        threads.sort_by(|a, b| {
            { b.archived_at.cmp(&a.archived_at) }.then_with(|| b.row.id.cmp(&a.row.id))
        });
        Group {
            project: project.id.clone(),
            title: project.title.clone(),
            path: path_term(&project.workspace_root),
            threads,
        }
    });
    Ok(groups.filter(|group| !group.threads.is_empty()).collect())
}

/// The folder without the user's home (`projectSearchPathTerm`), so that a search for a name does
/// not find every project under it.
fn path_term(root: &str) -> String {
    let normalized = root.replace('\\', "/");
    let mut segments: Vec<&str> = normalized
        .split('/')
        .filter(|one| !one.is_empty())
        .collect();
    if segments.first().is_some_and(|one| is_drive(one)) {
        segments.remove(0);
    }
    let lower: Vec<String> = segments.iter().map(|one| one.to_lowercase()).collect();
    let lower: Vec<&str> = lower.iter().map(String::as_str).collect();
    let skip = match lower.as_slice() {
        ["users" | "home", ..] => 2,
        ["root", ..] => 1,
        ["var", "home", ..] => 3,
        ["mnt", drive, "users", ..] if drive.chars().count() == 1 => 4,
        _ => 0,
    };
    segments.get(skip..).unwrap_or_default().join("/")
}

fn is_drive(segment: &str) -> bool {
    let mut letters = segment.chars();
    letters.next().is_some_and(|one| one.is_ascii_alphabetic())
        && letters.next() == Some(':')
        && letters.next().is_none()
}

/// The groups that match the query, their threads still in archive order. A project whose title
/// matches shows all of its threads; else a thread is shown when the project's title or folder
/// holds the query, or each word of it is in the thread's title, branch or project.
#[must_use]
pub fn search(groups: Vec<Group>, query: &str) -> Vec<Group> {
    let query = find::fold(query);
    if query.is_empty() {
        return groups;
    }
    let holds = |text: &str| find::fold(text).contains(&query);
    let found = groups.into_iter().map(|mut group| {
        if !holds(&group.title) && !holds(&group.path) {
            group.threads.retain(|entry| {
                let fields = [
                    find::fold(&entry.row.title),
                    find::fold(entry.row.branch.as_deref().unwrap_or_default()),
                    find::fold(&group.title),
                ];
                query
                    .split(' ')
                    .all(|word| fields.iter().any(|field| field.contains(word)))
            });
        }
        group
    });
    found.filter(|group| !group.threads.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: &str, project: &str, title: &str, archived: &str) -> Value {
        json!({"id": id, "projectId": project, "title": title, "status": "idle",
            "branch": "topic/lamp", "createdAt": "2026-12-01T10:00:00.000Z",
            "updatedAt": "2026-12-01T10:00:00.000Z", "archivedAt": archived})
    }

    fn answer() -> Value {
        let mut counted = thread("b", "p1", "Lamp post", "2026-12-03T10:00:00.000Z");
        counted["messageCount"] = 4.into();
        json!({"snapshotSequence": 9,
        "projects": [
            {"id": "p1", "title": "Lighthouse", "workspaceRoot": "/home/keeper/code/beacon"},
            {"id": "empty", "title": "Nothing", "workspaceRoot": "/srv/nothing"},
            {"id": "p2", "title": "Harbour", "workspaceRoot": "C:\\Users\\keeper\\code\\quay"},
        ],
        "threads": [
            thread("a", "p1", "Older", "2026-12-02T10:00:00.000Z"),
            counted,
            thread("c", "p2", "Tide table", "2026-12-04T10:00:00.000Z"),
            thread("lost", "gone", "No project", "2026-12-04T10:00:00.000Z"),
        ]})
    }

    fn ids(groups: &[Group]) -> Vec<(&str, Vec<&str>)> {
        { groups.iter() }
            .map(|group| {
                let threads = group.threads.iter().map(|one| one.row.id.as_str());
                (group.title.as_str(), threads.collect())
            })
            .collect()
    }

    #[test]
    fn by_project_with_the_newest_archived_first() {
        let groups = read(&answer()).unwrap();
        assert_eq!(
            ids(&groups),
            [("Lighthouse", vec!["b", "a"]), ("Harbour", vec!["c"])]
        );
        assert_eq!(groups[0].threads[0].messages, Some(4));
        assert_eq!(groups[0].threads[1].messages, None);
        assert!(read(&json!({"threads": 1})).is_err());
    }

    #[test]
    fn a_search_finds_threads_projects_and_folders() {
        let found = |query: &str| {
            let groups = search(read(&answer()).unwrap(), query);
            let threads = groups.iter().flat_map(|group| &group.threads);
            threads.map(|one| one.row.id.clone()).collect::<Vec<_>>()
        };
        assert_eq!(found(""), ["b", "a", "c"]);
        assert_eq!(found("harbour"), ["c"]);
        assert_eq!(found("older"), ["a"]);
        assert_eq!(found("post LIGHT"), ["b"]);
        assert_eq!(found("topic/lamp"), ["b", "a", "c"]);
        assert_eq!(found("code/quay"), ["c"]);
        // The user's home is not part of what is searched.
        assert!(found("keeper").is_empty());
        assert_eq!(path_term("/var/home/keeper/code"), "code");
        assert_eq!(path_term("/mnt/c/Users/keeper/code"), "code");
    }
}
