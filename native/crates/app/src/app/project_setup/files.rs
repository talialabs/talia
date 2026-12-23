//! Choosing a picture of the project, or of this machine, as its icon
//! (`ProjectFaviconPickerDialog`).

use std::path::PathBuf;

use rune::TextEdit;
use talia_native_client::project_setup as rules;

use super::super::Main;

pub struct Files {
    pub project: String,
    pub cwd: String,
    pub query: TextEdit,
    /// The pictures the server last found, and for which words; none before the first answer.
    pub found: Option<(String, Vec<String>)>,
    pub problem: Option<String>,
}

impl Main {
    /// Opens the dialog for the project whose page is open.
    pub fn open_icon_files(&mut self) {
        let Some((_, project)) = self.project_page() else {
            return;
        };
        let files = Files {
            project: project.id.clone(),
            cwd: project.workspace_root.clone(),
            query: TextEdit::new(""),
            found: None,
            problem: None,
        };
        self.close_choice();
        self.project_setup.files = Some(files);
        self.search_icon_files();
    }

    #[must_use]
    pub fn icon_files(&self) -> Option<&Files> {
        self.project_setup.files.as_ref()
    }

    pub fn icon_files_mut(&mut self) -> Option<&mut Files> {
        self.project_setup.files.as_mut()
    }

    pub fn close_icon_files(&mut self) {
        self.project_setup.files = None;
    }

    /// Asks for the pictures the written words name.
    pub fn search_icon_files(&mut self) {
        let Some(files) = &self.project_setup.files else {
            return;
        };
        let (cwd, query) = (files.cwd.clone(), files.query.text.trim().to_owned());
        let call = rules::image_search(&cwd, &query);
        self.call(call, move |main, answer| {
            let Some(files) = &mut main.project_setup.files else {
                return;
            };
            // Words that were typed since are still being asked for.
            if files.cwd != cwd || files.query.text.trim() != query {
                return;
            }
            match answer {
                Ok(answer) => {
                    files.found = Some((query, rules::image_files(&answer)));
                    files.problem = None;
                }
                Err(refusal) => files.problem = Some(refusal.text),
            }
        });
    }

    /// Takes a picture as the icon.
    pub fn pick_icon_file(&mut self, path: &str) {
        let Some(files) = self.project_setup.files.take() else {
            return;
        };
        self.give_icon(&files.project, Some(path), None);
    }

    /// The first picture of the list, for Return.
    pub fn pick_first_icon_file(&mut self) {
        let found = self.project_setup.files.as_ref().and_then(|files| {
            let (query, found) = files.found.as_ref()?;
            (query == files.query.text.trim())
                .then(|| found.first().cloned())
                .flatten()
        });
        if let Some(path) = found {
            self.pick_icon_file(&path);
        }
    }

    /// Where a picture of this machine can be looked for: in the project's folder, when the
    /// server shown has this machine's files.
    #[must_use]
    pub fn icon_folder_here(&self) -> Option<PathBuf> {
        let files = self.project_setup.files.as_ref()?;
        self.has_these_files().then(|| PathBuf::from(&files.cwd))
    }
}
