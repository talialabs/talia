//! The files that define the server's workflows: their list, one in an editor, saving and
//! deleting. A draft stays when the page is left, so nothing written is lost.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::workflows::definitions::{self, Files, Problem};

use crate::app::Main;

#[derive(Default)]
pub struct State {
    /// The files are shown in the runs' place.
    shown: bool,
    files: Option<Files>,
    error: Option<String>,
    /// A read is under way, and whether another is wanted after it.
    reading: Option<bool>,
    /// The reload of the definitions the list stood at when the files were last read.
    revision: Option<u64>,
    open: Option<Open>,
    /// The draft of the open file.
    editor: Option<TextEdit>,
    /// The name of a new file, while it is asked for.
    naming: Option<TextEdit>,
    /// The open file's deletion is asked about.
    deleting: bool,
    delete_said: Option<Deleted>,
    /// Where a person wants to go while their draft is unsaved.
    leaving: Option<Leave>,
}

impl State {
    /// The page is left: the draft stays, the questions about it do not.
    pub(super) fn leave(&mut self) {
        self.deleting = false;
        self.leaving = None;
    }
}

/// The file in the editor.
pub struct Open {
    pub name: String,
    /// The text the draft started from.
    base: String,
    /// The text on disk, as last taken note of.
    seen: String,
    /// How often the disk changed under a draft, and the change that is not settled yet.
    changes: u64,
    stale: Option<u64>,
    /// What the last save found wrong.
    pub problems: Vec<Problem>,
    /// The last save wrote the file, so its problems are why it does not run.
    pub written: bool,
    pub failure: Option<String>,
    /// The text a save under way is writing.
    saving: Option<String>,
    saved: bool,
    removing: bool,
}

impl Open {
    fn new(name: &str, source: &str) -> Self {
        Self {
            name: name.to_owned(),
            base: source.to_owned(),
            seen: source.to_owned(),
            changes: 0,
            stale: None,
            problems: Vec::new(),
            written: false,
            failure: None,
            saving: None,
            saved: false,
            removing: false,
        }
    }
}

/// What the last delete said.
pub struct Deleted {
    /// The file it is shown with; none for the list, once the file is gone.
    pub at: Option<String>,
    pub problems: Vec<Problem>,
    pub gone: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    /// From the file to the list of files.
    List,
    /// Back to the runs.
    Runs,
}

fn same(one: &str, other: &str) -> bool {
    one.replace("\r\n", "\n") == other.replace("\r\n", "\n")
}

impl Main {
    #[must_use]
    pub fn definitions_shown(&self) -> bool {
        self.workflows.files.shown
    }

    #[must_use]
    pub fn definitions(&self) -> Option<&Files> {
        self.workflows.files.files.as_ref()
    }

    #[must_use]
    pub fn definitions_error(&self) -> Option<&str> {
        self.workflows.files.error.as_deref()
    }

    #[must_use]
    pub fn definition_editor(&self) -> Option<&TextEdit> {
        self.workflows.files.editor.as_ref()
    }

    #[must_use]
    pub fn definition_naming(&self) -> Option<&TextEdit> {
        self.workflows.files.naming.as_ref()
    }

    #[must_use]
    pub fn definition_file(&self) -> Option<&Open> {
        self.workflows.files.open.as_ref()
    }

    #[must_use]
    pub fn delete_said(&self) -> Option<&Deleted> {
        let said = self.workflows.files.delete_said.as_ref()?;
        let open = self.definition_file().map(|open| &open.name);
        (said.at.as_ref() == open).then_some(said)
    }

    pub fn open_definitions(&mut self) {
        self.workflows.files.shown = true;
        self.read_definitions();
    }

    /// Reads the files again, one read at a time.
    pub(super) fn read_definitions(&mut self) {
        let state = &mut self.workflows.files;
        if !state.shown {
            return;
        }
        if let Some(again) = &mut state.reading {
            *again = true;
            return;
        }
        state.reading = Some(false);
        state.revision = self
            .workflows
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.revision);
        let call = Call::read(definitions::GET, serde_json::json!({}));
        self.call(call, |main, answer| {
            let again = main.workflows.files.reading.take() == Some(true);
            match answer {
                Ok(value) => main.set_definitions(&value),
                Err(refusal) => main.workflows.files.error = Some(refusal.text),
            }
            if again {
                main.read_definitions();
            }
        });
    }

    /// The list moved on to another reload of the files.
    pub(super) fn follow_definitions(&mut self) {
        let revision = self
            .workflows
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.revision);
        if revision != self.workflows.files.revision {
            self.read_definitions();
        }
    }

    /// The files as `workflows.getDefinition` answers. Scenes give their own.
    pub fn set_definitions(&mut self, value: &Value) {
        let Some(files) = Files::read(value) else {
            return;
        };
        let state = &mut self.workflows.files;
        state.error = None;
        if let Some(open) = &mut state.open {
            let source = files.file(&open.name).map_or("", |file| &file.source);
            if source != open.seen {
                source.clone_into(&mut open.seen);
                let dirty =
                    (state.editor.as_ref()).is_some_and(|editor| !same(&editor.text, &open.base));
                // A change that lands while a save is out is never the save's own unless it is
                // the saved text itself (`diskChange`).
                let changed = match &open.saving {
                    Some(saving) => saving != source,
                    None if open.base == source => {
                        open.stale = None;
                        false
                    }
                    None if dirty => true,
                    None => {
                        source.clone_into(&mut open.base);
                        state.editor = Some(TextEdit::new(source));
                        open.problems.clear();
                        open.failure = None;
                        open.saved = false;
                        open.stale = None;
                        false
                    }
                };
                if changed {
                    open.changes += 1;
                    open.stale = Some(open.changes);
                }
            } else if open.written
                && files
                    .file(&open.name)
                    .is_none_or(|file| file.problems.is_empty())
                && state.files.as_ref().is_some_and(|old| old != &files)
            {
                // Why a saved file did not run is old news once the server loads it cleanly.
                open.problems.clear();
            }
        }
        state.files = Some(files);
    }

    pub fn open_definition(&mut self, name: &str) {
        let state = &mut self.workflows.files;
        let file = state.files.as_ref().and_then(|files| files.file(name));
        let (source, draft) = match file {
            Some(file) => (file.source.clone(), file.source.clone()),
            // A file the folder does not have yet exists once it is saved.
            None => (String::new(), definitions::TEMPLATE.to_owned()),
        };
        state.open = Some(Open::new(name, &source));
        state.editor = Some(TextEdit::new(&draft));
        state.delete_said = None;
        state.naming = None;
    }

    /// Asks for the name of a new file, or gives up asking.
    pub fn name_definition(&mut self, ask: bool) {
        self.workflows.files.naming = ask.then(|| TextEdit::new(""));
    }

    pub(crate) fn naming_mut(&mut self) -> &mut TextEdit {
        self.workflows
            .files
            .naming
            .get_or_insert_with(|| TextEdit::new(""))
    }

    /// Opens the new file that was named.
    pub fn create_definition(&mut self) {
        let name = (self.workflows.files.naming.as_ref())
            .and_then(|field| definitions::file_name(&field.text));
        if let Some(name) = name {
            self.open_definition(&name);
        }
    }

    pub(crate) fn editor_mut(&mut self) -> &mut TextEdit {
        self.workflows
            .files
            .editor
            .get_or_insert_with(|| TextEdit::new(""))
    }

    /// The draft differs from what is on disk.
    #[must_use]
    pub fn definition_dirty(&self) -> bool {
        let state = &self.workflows.files;
        match (&state.open, &state.editor) {
            (Some(open), Some(editor)) => !same(&editor.text, &open.base),
            _ => false,
        }
    }

    #[must_use]
    pub fn definition_saving(&self) -> bool {
        self.definition_file()
            .is_some_and(|open| open.saving.is_some())
    }

    #[must_use]
    pub fn definition_busy(&self) -> bool {
        self.definition_file()
            .is_some_and(|open| open.saving.is_some() || open.removing)
    }

    /// The file changed on disk under the draft.
    #[must_use]
    pub fn definition_stale(&self) -> bool {
        self.definition_file()
            .is_some_and(|open| open.stale.is_some())
    }

    /// "Checking…", "Unsaved changes" or "Saved and running".
    #[must_use]
    pub fn definition_status(&self) -> Option<&'static str> {
        let open = self.definition_file()?;
        if open.saving.is_some() {
            return Some("Checking…");
        }
        if self.definition_dirty() {
            return Some("Unsaved changes");
        }
        let loads = (self.definitions())
            .and_then(|files| files.file(&open.name))
            .is_none_or(|file| file.problems.is_empty());
        (open.saved && open.problems.is_empty() && open.failure.is_none() && loads)
            .then_some("Saved and running")
    }

    pub fn save_definition(&mut self) {
        if !self.definition_dirty() || self.definition_busy() {
            return;
        }
        let state = &mut self.workflows.files;
        let (Some(open), Some(editor)) = (&mut state.open, &state.editor) else {
            return;
        };
        let source = editor.text.clone();
        open.saving = Some(source.clone());
        open.failure = None;
        // Saving over a change on disk that was already shown is a choice.
        let overwrote = open.stale;
        let name = open.name.clone();
        let call = Call::change(definitions::SAVE, definitions::save(&name, &source));
        self.call(call, move |main, answer| {
            let open = main.workflows.files.open.as_mut();
            if let Some(open) = open.filter(|open| open.name == name) {
                open.saving = None;
                match answer {
                    Ok(value) => {
                        let (changed, problems) = definitions::change(&value);
                        open.problems = problems;
                        open.written = changed;
                        if changed {
                            open.base = source;
                            open.saved = true;
                            if open.stale == overwrote {
                                open.stale = None;
                            }
                        }
                    }
                    Err(refusal) => open.failure = Some(refusal.text),
                }
            }
            main.read_definitions();
        });
    }

    /// Takes the file as it is on disk and drops the draft.
    pub fn adopt_definition(&mut self) {
        let state = &mut self.workflows.files;
        let Some(open) = &mut state.open else {
            return;
        };
        let seen = open.seen.clone();
        state.editor = Some(TextEdit::new(&seen));
        *open = Open::new(&open.name, &seen);
    }

    /// The name of the file whose deletion is asked about.
    #[must_use]
    pub fn deleting_definition(&self) -> Option<&str> {
        let state = &self.workflows.files;
        let open = state.open.as_ref()?;
        state.deleting.then_some(open.name.as_str())
    }

    pub fn ask_delete_definition(&mut self) {
        if !self.definition_busy() {
            self.workflows.files.deleting = true;
        }
    }

    pub fn answer_delete_definition(&mut self, yes: bool) {
        let state = &mut self.workflows.files;
        if !std::mem::take(&mut state.deleting) || !yes {
            return;
        }
        let Some(open) = &mut state.open else {
            return;
        };
        open.removing = true;
        let name = open.name.clone();
        state.delete_said = None;
        let call = Call::change(definitions::DELETE, definitions::delete(&name));
        self.call(call, move |main, answer| {
            let state = &mut main.workflows.files;
            if let Some(open) = &mut state.open
                && open.name == name
            {
                open.removing = false;
            }
            match answer {
                Ok(value) => {
                    let (gone, problems) = definitions::change(&value);
                    if !problems.is_empty() {
                        state.delete_said = Some(Deleted {
                            at: (!gone).then(|| name.clone()),
                            problems,
                            gone,
                        });
                    }
                    if gone && state.open.as_ref().is_some_and(|open| open.name == name) {
                        state.open = None;
                        state.editor = None;
                    }
                }
                Err(refusal) => {
                    state.delete_said = Some(Deleted {
                        at: Some(name.clone()),
                        problems: vec![Problem {
                            message: refusal.text,
                            line: None,
                        }],
                        gone: false,
                    });
                }
            }
            main.read_definitions();
        });
    }

    /// Goes to the list of files or back to the runs; an unsaved draft is asked about first.
    pub fn leave_definition(&mut self, to: Leave) {
        if self.definition_dirty() {
            self.workflows.files.leaving = Some(to);
        } else {
            self.leave_to(to);
        }
    }

    #[must_use]
    pub fn leaving_definition(&self) -> bool {
        self.workflows.files.leaving.is_some()
    }

    pub fn answer_leave_definition(&mut self, yes: bool) {
        if let Some(to) = self.workflows.files.leaving.take()
            && yes
        {
            self.leave_to(to);
        }
    }

    fn leave_to(&mut self, to: Leave) {
        let state = &mut self.workflows.files;
        state.open = None;
        state.editor = None;
        state.delete_said = None;
        state.naming = None;
        if to == Leave::Runs {
            state.shown = false;
        }
    }
}
