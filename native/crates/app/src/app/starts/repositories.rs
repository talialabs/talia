//! The repositories a new worktree takes in a project of several (`useWorktreeRepositoryChoices.ts`
//! and `worktreeRepositoryChoiceStore.ts`). What was chosen is kept per project on this device.

use serde_json::{Map, Value, json};
use talia_native_client::Call;
use talia_native_client::connection::State as Connection;
use talia_native_client::starts::repositories::{self, Choice, Selection};
use talia_native_client::threads::Mode;

use crate::app::Main;

/// The key of the device's preferences: by project, `repositories` and `baseBranch`.
const KEPT: &str = "worktreeRepositoryChoices";

impl Main {
    /// The project keeps repositories in folders of its own.
    pub(in crate::app) fn tracks_folders(&self, project: &str) -> bool {
        { self.view.shell.projects.iter() }
            .any(|one| one.id == project && one.tracks_folders && !self.is_scratch(one))
    }

    /// Asks for the folders of the project of a new thread, when it tracks several.
    pub(in crate::app) fn ask_repositories(&mut self, id: &str) {
        let Some(draft) = self.threads.draft_mut(id) else {
            return;
        };
        let (project, root) = (draft.row.project_id.clone(), draft.row.root.clone());
        let tracked = self.tracks_folders(&project);
        // Until the server says otherwise, one of them is a repository.
        let known = self.starts.repositories.get(&project);
        let git = tracked && known.is_none_or(|folders| folders.git);
        if let Some(draft) = self.threads.draft_mut(id) {
            draft.tracks = git;
        }
        if !tracked || !matches!(self.view.connection, Connection::Connected { .. }) {
            return;
        }
        let call = Call::read("workspace.listFolders", repositories::list(&project));
        let id = id.to_owned();
        self.call(call, move |main, answer| match answer {
            Ok(answer) => {
                let read = repositories::read(&answer, &root);
                let git = read.git;
                main.starts.repositories.insert(project.clone(), read);
                let draft = main.threads.draft_mut(&id);
                // Another project can have been chosen since.
                if let Some(draft) = draft.filter(|one| one.row.project_id == project) {
                    draft.tracks = git;
                }
                main.close_lost_workspaces();
            }
            Err(refusal) => main.say_here(refusal.text),
        });
    }

    fn kept(&self, project: &str) -> Value {
        self.device().value(KEPT)[project].clone()
    }

    fn keep_for(&mut self, project: &str, field: &str, value: Value) {
        self.change_preference(KEPT, |kept| {
            let mut all = match kept {
                Value::Object(all) => all,
                _ => Map::new(),
            };
            let one = all.entry(project).or_insert_with(|| json!({}));
            one[field] = value;
            Value::Object(all)
        });
    }

    fn chosen_repositories(&self, project: &str) -> Option<Vec<String>> {
        let kept = self.kept(project);
        let paths = kept["repositories"].as_array()?;
        let paths = paths.iter().filter_map(Value::as_str);
        Some(paths.map(str::to_owned).collect())
    }

    /// The branch typed for the repositories of a folder that is none itself.
    #[must_use]
    pub fn repository_base(&self, project: &str) -> String {
        let kept = self.kept(project);
        kept["baseBranch"].as_str().unwrap_or_default().to_owned()
    }

    /// The repositories the new thread that is open can take and which it takes: none where
    /// nothing is to be chosen.
    #[must_use]
    pub fn repository_choices(&self) -> Option<(&[Choice], Selection)> {
        let draft = self.new_draft()?;
        if !draft.tracks || draft.mode() != Mode::Worktree || draft.held().is_some() {
            return None;
        }
        let project = &draft.row.project_id;
        let choices = &self.starts.repositories.get(project)?.choices;
        if choices.is_empty() {
            return None;
        }
        let chosen = self.chosen_repositories(project);
        let selection = repositories::selection(Some(choices), chosen.as_deref());
        Some((choices, selection))
    }

    /// What a launch of this project says it chose.
    pub(in crate::app) fn sent_repositories(&self, project: &str) -> Option<Vec<String>> {
        let folders = self.starts.repositories.get(project);
        let choices = folders.map(|folders| folders.choices.as_slice());
        let chosen = self.chosen_repositories(project);
        repositories::selection(choices, chosen.as_deref()).send
    }

    fn choose_repositories(&mut self, paths: Vec<String>) {
        if let Some(draft) = self.new_draft() {
            let project = draft.row.project_id.clone();
            self.keep_for(&project, "repositories", json!(paths));
        }
    }

    pub fn toggle_repository(&mut self, path: &str) {
        let Some((choices, selection)) = self.repository_choices() else {
            return;
        };
        let paths = { choices.iter() }
            .filter(|one| selection.selected.contains(&one.path) != (one.path == path))
            .map(|one| one.path.clone())
            .collect();
        self.choose_repositories(paths);
    }

    pub fn select_repositories(&mut self, all: bool) {
        let Some((choices, _)) = self.repository_choices() else {
            return;
        };
        let paths = { choices.iter() }.filter(|_| all);
        let paths = paths.map(|one| one.path.clone()).collect();
        self.choose_repositories(paths);
    }

    /// The field of the base branch was written in.
    pub fn base_typed(&mut self) {
        let Some(draft) = self.new_draft() else {
            return;
        };
        let project = draft.row.project_id.clone();
        let typed = self.starts.base.text.trim().to_owned();
        self.keep_for(&project, "baseBranch", typed.into());
    }
}
