//! Choosing a picture of the project, or of this machine, as its icon
//! (`ProjectFaviconPickerDialog`).

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use rune::{Pixels, TextEdit};
use talia_native_client::project_setup as rules;

use super::super::Main;
use crate::app::notices::Notice;

pub struct Files {
    pub project: String,
    pub cwd: String,
    pub query: TextEdit,
    /// The pictures the server last found, and for which words; none before the first answer.
    pub found: Option<(String, Vec<String>)>,
    pub problem: Option<String>,
    /// The small pictures of the rows, by path: none while one is asked for, or if there is none
    /// to be had.
    pub(super) thumbnails: HashMap<String, Option<Pixels>>,
    /// The rows that are drawn.
    seen: Range<usize>,
}

impl Files {
    #[must_use]
    pub fn path(&self, index: usize) -> Option<&str> {
        let (_, found) = self.found.as_ref()?;
        found.get(index).map(String::as_str)
    }

    #[must_use]
    pub fn thumbnail(&self, path: &str) -> Option<&Pixels> {
        self.thumbnails.get(path)?.as_ref()
    }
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
            thumbnails: HashMap::new(),
            seen: 0..0,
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
                    // The list says which rows are drawn only when their number changes.
                    main.load_thumbnails();
                }
                Err(refusal) => files.problem = Some(refusal.text),
            }
        });
    }

    /// These rows are drawn: their pictures are asked for, and no others.
    pub fn show_icon_files(&mut self, seen: Range<usize>) {
        if let Some(files) = &mut self.project_setup.files {
            files.seen = seen;
        }
        self.load_thumbnails();
    }

    fn load_thumbnails(&mut self) {
        let Some(files) = &self.project_setup.files else {
            return;
        };
        let wanted: Vec<String> = (files.seen.clone())
            .filter_map(|index| files.path(index))
            .filter(|path| !files.thumbnails.contains_key(*path))
            .map(str::to_owned)
            .collect();
        let cwd = files.cwd.clone();
        for path in wanted {
            self.load_thumbnail(cwd.clone(), path);
        }
    }

    /// Takes a picture of this machine as the icon: one in the project's folder by its place there,
    /// where other machines have it too.
    pub fn pick_icon_file_here(&mut self, path: &Path) {
        let Some(files) = &self.project_setup.files else {
            return;
        };
        let folder = Path::new(&files.cwd);
        // The folder may be written in another way than the dialog has it: through a link, or in
        // other letters where the disk takes them as the same.
        let real = || Some((path.canonicalize().ok()?, folder.canonicalize().ok()?));
        let inside = match path.strip_prefix(folder) {
            Ok(inside) => Some(inside.to_owned()),
            Err(_) => real().and_then(|(path, folder)| {
                let inside = path.strip_prefix(folder).ok();
                inside.map(Path::to_owned)
            }),
        };
        let parts = inside.as_ref().map(|inside| {
            let parts = inside.iter().map(|part| part.to_str());
            parts.collect::<Option<Vec<_>>>()
        });
        let written = match parts {
            Some(parts) => parts.map(|parts| parts.join("/")),
            None => path.to_str().map(str::to_owned),
        };
        match written {
            Some(path) => self.pick_icon_file(&path),
            None => {
                self.notify(Notice::warning("This path cannot be used"));
            }
        }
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
