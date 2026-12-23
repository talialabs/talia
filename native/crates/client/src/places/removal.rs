//! Removing a project: what the user is asked first, and what the server is then told. Nothing of
//! it touches the files on disk; the project's threads are deleted.

use std::time::Duration;

use serde_json::json;

use crate::client::Call;
use crate::shell::ShellView;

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

/// None for a project the list does not have.
#[must_use]
pub fn removal(shell: &ShellView, project: &str) -> Option<Removal> {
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
    question.push("This removes only the project entries, not the files on disk.".to_owned());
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
            })],
            threads: rows.collect(),
            loaded: true,
            copied: false,
            removals: 0,
            approving: Default::default(),
            sequence: Some(7),
        }
    }

    #[test]
    fn the_question_counts_the_threads_that_are_listed() {
        let removal = removal(&shell(&[("a", true), ("b", false)]), "p").expect("a project");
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
        let removal = removal(&shell(&[]), "p").expect("a project");
        assert_eq!(removal.question[0], "Remove project \"Lantern\"?");
        assert!(removal.question[2].starts_with("Any archived threads"));
        assert_eq!(super::removal(&shell(&[]), "q"), None);
    }
}
