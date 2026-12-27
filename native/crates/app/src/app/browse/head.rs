//! The head of an open file: the steps of its path, whose lists open below them
//! (`FileBreadcrumbs.tsx`), and the list of the editors it opens in.

use super::{Entry, calls};
use crate::app::Main;
use crate::app::pane::PaneId;
use crate::app::right::Surface;
use crate::browse_view::EXPLORER_OPEN;

/// The list that is open in the head of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    pub pane: PaneId,
    /// The file whose head it is.
    pub file: String,
    pub shows: Shows,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shows {
    Editors,
    /// What is in a folder: opened at the step `root`, and gone down from there to `at`.
    Folder {
        root: String,
        at: String,
    },
}

/// What is known of a folder's contents.
pub enum Contents<'a> {
    Loading,
    Failed,
    Entries(&'a [Entry]),
}

/// One step of a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub label: String,
    /// `""` is the project's folder.
    pub path: String,
}

/// The file is not one of the project's: its path begins at the machine's root or the home.
#[must_use]
pub fn outside(path: &str) -> bool {
    let drive = path.as_bytes();
    let drive = drive.len() > 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':';
    path.starts_with(['/', '~', '\\']) || drive
}

/// The steps from the project to the file (`fileBreadcrumbs`).
#[must_use]
pub fn steps(project: &str, path: &str) -> Vec<Step> {
    let mut steps = Vec::new();
    if !outside(path) {
        steps.push(Step {
            label: project.to_owned(),
            path: String::new(),
        });
    }
    let mut from = 0;
    for part in path.split('/') {
        let end = from + part.len();
        if !part.is_empty() && part != "." {
            steps.push(Step {
                label: part.to_owned(),
                path: path[..end].to_owned(),
            });
        }
        from = end + 1;
    }
    steps
}

impl Main {
    /// The list that is open in the head of a file of this pane.
    #[must_use]
    pub fn file_head(&self) -> Option<&Head> {
        let head = self.browse.head.as_ref()?;
        let shown = matches!(self.surface(), Some(Surface::File(path)) if *path == head.file);
        (head.pane == self.pane() && shown).then_some(head)
    }

    /// Another tab of the pane is shown: a list of the file that was there is gone with it.
    pub(crate) fn drop_file_head(&mut self) {
        let here = { self.browse.head.as_ref() }.is_some_and(|head| head.pane == self.pane());
        if here && self.file_head().is_none() {
            self.browse.head = None;
        }
    }

    pub fn close_file_head(&mut self) {
        self.browse.head = None;
    }

    /// Opens or closes a list in the head of `file`.
    pub fn toggle_file_head(&mut self, file: &str, shows: Shows) {
        let open = self.file_head().is_some_and(|head| {
            head.file == file
                && match (&head.shows, &shows) {
                    (Shows::Folder { root, .. }, Shows::Folder { root: next, .. }) => root == next,
                    (one, other) => one == other,
                }
        });
        if open {
            self.browse.head = None;
            return;
        }
        let folder = match &shows {
            Shows::Folder { at, .. } => Some(at.clone()),
            Shows::Editors => None,
        };
        self.browse.head = Some(Head {
            pane: self.pane(),
            file: file.to_owned(),
            shows,
        });
        if let Some(folder) = folder {
            self.list_step(&folder);
        }
    }

    /// The open list shows another folder.
    pub fn step_to(&mut self, folder: &str) {
        if let Some(Head {
            shows: Shows::Folder { at, .. },
            ..
        }) = &mut self.browse.head
        {
            folder.clone_into(at);
            self.list_step(folder);
        }
    }

    /// Asks for a folder's contents where they are not there or not current; `step_to` the same
    /// folder asks again for one that failed.
    fn list_step(&mut self, folder: &str) {
        let Some(cwd) = self.project_folder() else {
            return;
        };
        let tree = self.browse.trees.entry(cwd.clone());
        tree.failed.remove(folder);
        let current = tree.folders.contains_key(folder) && !tree.stale.contains(folder);
        if !current && !tree.asking.contains(folder) {
            self.list_tree_folder(&cwd, folder.to_owned());
        }
    }

    #[must_use]
    pub fn contents(&self, folder: &str) -> Contents<'_> {
        let Some(tree) = self.tree() else {
            return Contents::Loading;
        };
        match tree.folders.get(folder) {
            Some(entries) => Contents::Entries(entries),
            None if tree.failed.contains_key(folder) => Contents::Failed,
            None => Contents::Loading,
        }
    }

    /// Shows a folder of the open file's path in the tree beside it, or in its place where the pane
    /// has no room for both.
    pub fn show_folder(&mut self, folder: &str, file: &str, stacked: bool) {
        self.browse.head = None;
        let Some(cwd) = self.project_folder() else {
            return;
        };
        let tree = self.browse.trees.entry(cwd);
        let mut at = folder;
        while !at.is_empty() {
            tree.open.insert(at.to_owned());
            at = calls::parent(at);
        }
        if stacked {
            self.browse_in_place(Some(file.to_owned()));
        } else if self.browse.explorer_hidden {
            self.browse.explorer_hidden = false;
            self.keep_preference(EXPLORER_OPEN, true.into());
        }
        self.load_shown_tree();
    }

    /// Opens the file in an editor chosen from the list, which "Open in …" takes from then on.
    pub fn open_file_in(&mut self, file: &str, editor: &'static str, name: &str) {
        self.browse.head = None;
        if let Some(full) = self.absolute(file) {
            self.open_file_there(full, editor, format!("Could not open in {name}"));
        }
    }

    /// The path of a file is drawn, `wide` points across. True when it was another file's, or had
    /// other room: its end is to be shown then.
    pub fn steps_drawn(&mut self, file: &str, wide: f32) -> bool {
        let pane = self.pane();
        let was = self.browse.steps.insert(pane, (file.to_owned(), wide));
        was.is_none_or(|(before, room)| before != file || (room - wide).abs() > 0.5)
    }
}
