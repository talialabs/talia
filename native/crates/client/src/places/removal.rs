//! Removing a project: what the user is asked first, and what the server is then told. The
//! project's threads are deleted. The files on disk stay, unless the server's settings have it
//! delete the worktrees of deleted threads: then the question says so.

use std::time::Duration;

use serde_json::{Value, json};

use crate::client::Call;
use crate::shell::ShellView;
use crate::threads::delete;

/// A removal the user has yet to agree to (`planProjectRemoval`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removal {
    pub project: String,
    pub title: String,
    /// The question, a line to each sentence.
    pub question: Vec<String>,
    /// The threads the question counted: the server refuses when the project has got one since.
    pub threads: Vec<String>,
    /// How far the list had been read when they were counted.
    pub sequence: Option<i64>,
}

/// What happens to the files, which is up to the server's settings (`resolveWorktreeCleanup`).
fn of_the_disk(config: &Value, root: &str, project: &str) -> &'static str {
    if !delete::removed_by_server(config, project) {
        "This removes only the project entries, not the files on disk."
    } else if delete::scratch(config, root) {
        "The server also deletes the folders of these chats from disk, with the files in them, as \
         the Storage settings say."
    } else {
        "The server also deletes the worktrees of these threads from disk, as the Storage settings \
         say. The project's own folder stays."
    }
}

/// What the row that removes a project says of it. `config` is the server's configuration.
#[must_use]
pub fn described(config: &Value, root: &str, project: &str) -> &'static str {
    if !delete::removed_by_server(config, project) {
        "Deletes the project entry and its threads. Files on disk are not touched."
    } else if delete::scratch(config, root) {
        "Deletes the project entry and its threads. The server also deletes the chats' folders \
         from disk, as the Storage settings say."
    } else {
        "Deletes the project entry and its threads. The server also deletes the threads' worktrees \
         from disk, as the Storage settings say."
    }
}

/// None for a project the list does not have. `config` is the server's configuration.
#[must_use]
pub fn removal(shell: &ShellView, config: &Value, project: &str) -> Option<Removal> {
    let found = shell.projects.iter().find(|one| one.id == project)?;
    let of_it = shell.threads.iter().filter(|row| row.project_id == project);
    // Side chats and subagents go with their parent and are not counted.
    let listed = of_it.clone().filter(|row| row.listed).count();
    let title = &found.title;
    let mut question = vec![
        match listed {
            0 => format!("Remove project \"{title}\"?"),
            1 => format!("Remove project \"{title}\" and delete its 1 thread?"),
            count => format!("Remove project \"{title}\" and delete its {count} threads?"),
        },
        format!("Path: {}", found.workspace_root),
    ];
    question.push(
        match listed {
            0 => "Any archived threads are deleted from talia. Provider sessions are kept.",
            _ => {
                "Those threads and any archived threads are deleted from talia. Provider sessions \
                 are kept."
            }
        }
        .to_owned(),
    );
    question.push(of_the_disk(config, &found.workspace_root, project).to_owned());
    question.push("This action cannot be undone.".to_owned());
    Some(Removal {
        project: project.to_owned(),
        title: title.clone(),
        question,
        threads: of_it.map(|row| row.id.clone()).collect(),
        sequence: shell.sequence,
    })
}

impl Removal {
    /// What removes it, once the user has agreed.
    #[must_use]
    pub fn call(&self, command: &str) -> Call {
        let mut payload = json!({
            "type": "project.delete", "commandId": command, "projectId": self.project,
            "force": true,
        });
        if let Some(sequence) = self.sequence {
            payload["expectedThreadIds"] = json!(self.threads);
            payload["snapshotSequence"] = sequence.into();
        }
        // The server deletes the threads one by one, which takes long for a project with many.
        Call::change("projects.mutate", payload).within(Duration::from_secs(600))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::shell::{ThreadRow, ThreadState};
    use crate::wire::Project;

    fn shell(threads: &[(&str, bool)]) -> ShellView {
        let rows = threads.iter().map(|(id, listed)| {
            let mut row = ThreadRow::sample(id, "A thread", "Lantern", ThreadState::Idle, 0);
            row.listed = *listed;
            Arc::new(row)
        });
        ShellView {
            lists: 1,
            settled: Arc::default(),
            tasks: Arc::default(),
            projects: vec![Arc::new(Project {
                id: "p".into(),
                title: "Lantern".into(),
                has_custom_title: false,
                updated_at: String::new(),
                workspace_root: "/srv/lantern".into(),
                scripts: Vec::new(),
                repository_identity: None,
                favicon_path: None,
                project_icon: None,
                tracks_folders: false,
                pinned: false,
                archived: false,
                created_at: String::new(),
            })],
            threads: rows.collect(),
            loaded: true,
            copied: false,
            removals: 0,
            approving: Default::default(),
            questioning: Default::default(),
            sequence: Some(7),
        }
    }

    #[test]
    fn the_question_counts_the_threads_that_are_listed() {
        let shell = shell(&[("a", true), ("b", false)]);
        let removal = removal(&shell, &Value::Null, "p").expect("a project");
        assert_eq!(
            removal.question,
            [
                "Remove project \"Lantern\" and delete its 1 thread?",
                "Path: /srv/lantern",
                "Those threads and any archived threads are deleted from talia. Provider sessions \
                 are kept.",
                "This removes only the project entries, not the files on disk.",
                "This action cannot be undone.",
            ]
        );
        // The server is told all of them that the list has.
        let payload = removal.call("c").payload;
        assert_eq!(payload["expectedThreadIds"], json!(["a", "b"]));
        assert_eq!(payload["snapshotSequence"], 7);
        assert_eq!(payload["force"], true);
    }

    #[test]
    fn a_project_without_threads_is_asked_about_more_shortly() {
        let removal = removal(&shell(&[]), &Value::Null, "p").expect("a project");
        assert_eq!(removal.question[0], "Remove project \"Lantern\"?");
        assert!(removal.question[2].starts_with("Any archived threads"));
        assert_eq!(super::removal(&shell(&[]), &Value::Null, "q"), None);
    }

    /// The question's and the row's word on the disk.
    fn said(config: &Value) -> (String, &'static str) {
        let removal = removal(&shell(&[("a", true)]), config, "p").expect("a project");
        let line = removal.question[3].clone();
        (line, described(config, "/srv/lantern", "p"))
    }

    #[test]
    fn files_on_disk_stay_where_the_server_keeps_the_worktrees() {
        let kept = json!({"settings": {"storageCleanup": {"worktreeOnDelete": true},
            "projectSettingsOverrides": {"p": {"worktreeCleanup": {"mode": "off"}}}}});
        for config in [Value::Null, kept] {
            let (line, row) = said(&config);
            assert!(line.ends_with("not the files on disk."), "{line}");
            assert!(row.ends_with("Files on disk are not touched."), "{row}");
        }
    }

    #[test]
    fn worktrees_the_server_deletes_are_said_to_go() {
        let all = json!({"settings": {"storageCleanup": {"worktreeOnDelete": true}}});
        let own = json!({"settings": {"projectSettingsOverrides": {"p": {"worktreeCleanup":
            {"mode": "custom", "rules": {"worktreeOnDelete": true}}}}}});
        for config in [all, own] {
            let (line, row) = said(&config);
            assert!(line.contains("deletes the worktrees"), "{line}");
            assert!(row.contains("the threads' worktrees"), "{row}");
        }
        // The folder of the chats without a project: what goes is not a worktree.
        let chats = json!({"scratchWorkspaceRoot": "/srv/lantern",
            "settings": {"storageCleanup": {"worktreeOnDelete": true}}});
        let (line, row) = said(&chats);
        assert!(line.contains("folders of these chats"), "{line}");
        assert!(row.contains("the chats' folders"), "{row}");
    }
}
