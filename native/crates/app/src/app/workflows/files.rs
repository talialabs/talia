//! The files that define the server's workflows: their list, one in an editor, saving and
//! deleting. A draft stays when the page is left, so nothing written is lost.

use std::collections::HashMap;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::workflows::definitions::{self, Files, Problem};

use super::{UNANSWERED, unanswered};
use crate::app::Main;
use crate::app::notices::Notice;
use crate::app::pages::Page;

#[derive(Default)]
pub struct State {
    /// The files are shown in the runs' place.
    shown: bool,
    files: Option<Files>,
    error: Option<String>,
    /// A read is under way, and whether another is wanted after it.
    reading: Option<bool>,
    /// To be opened once they are read.
    wanted: Option<String>,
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
    /// How often a file was opened: an answer is for the opening it was asked from.
    opens: u64,
    /// By name: the save or delete that has no answer yet. One at a time for a file.
    out: HashMap<String, Out>,
}

enum Out {
    /// The text it writes, the change on disk that had been shown, and the opening it was asked
    /// from.
    Save(String, Option<u64>, u64),
    Delete,
}

impl State {
    /// The page is left: the draft stays, the questions about it do not.
    pub(super) fn leave(&mut self) {
        self.deleting = false;
        self.leaving = None;
    }

    /// What a person was writing on the screen this one takes the place of. The files are read
    /// again, and what had no answer may or may not have been done.
    pub(super) fn take_over(&mut self, old: State) {
        self.shown = old.shown;
        self.naming = old.naming;
        self.open = old.open;
        self.editor = old.editor;
        self.opens = old.opens;
        let Some(open) = &mut self.open else {
            return;
        };
        match old.out.into_iter().find(|(name, _)| *name == open.name) {
            Some((_, Out::Save(sent, overwrote, id))) if id == open.id => {
                open.unanswered = Some((sent, overwrote));
            }
            // Sent from an earlier opening: what is read says what became of it.
            Some((_, Out::Save(..))) => {}
            Some((name, Out::Delete)) => self.delete_said = Some(Deleted::unanswered(name)),
            None => {}
        }
    }
}

/// The file in the editor.
pub struct Open {
    id: u64,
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
    /// The text of a save that got no answer, and the change on disk it was sent over.
    unanswered: Option<(String, Option<u64>)>,
    saved: bool,
}

impl Open {
    fn new(name: &str, source: &str) -> Self {
        Self {
            id: 0,
            name: name.to_owned(),
            base: source.to_owned(),
            seen: source.to_owned(),
            changes: 0,
            stale: None,
            problems: Vec::new(),
            written: false,
            failure: None,
            unanswered: None,
            saved: false,
        }
    }

    /// The last save got no answer.
    #[must_use]
    pub fn unanswered(&self) -> bool {
        self.unanswered.is_some()
    }
}

/// What the last delete said.
pub struct Deleted {
    /// The file it is shown with; none for the list, once the file is gone.
    pub at: Option<String>,
    pub problems: Vec<Problem>,
    pub gone: bool,
    /// No answer came: it may have been done.
    pub unanswered: bool,
}

impl Deleted {
    fn unanswered(name: String) -> Self {
        Self {
            at: Some(name),
            problems: Vec::new(),
            gone: false,
            unanswered: true,
        }
    }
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

    /// Puts the caret at the start of the line a problem names; the editor brings it into sight
    /// as it takes the keyboard.
    pub fn go_to_definition_line(&mut self, line: u64) {
        let Some(editor) = &mut self.workflows.files.editor else {
            return;
        };
        if let Some(range) = definitions::line_range(&editor.text, line) {
            editor.set_caret(range.start);
        }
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
        self.note_page(Page::Workflows);
    }

    /// The page's tab says that the files are shown, and which one is open. What is written in one
    /// stays where it is.
    pub(super) fn take_chosen_file(&mut self, files: Option<Option<String>>) {
        if self.definition_dirty() {
            return;
        }
        let state = &mut self.workflows.files;
        state.shown = files.is_some();
        let file = files.flatten();
        if state.open.as_ref().map(|open| &open.name) != file.as_ref() {
            state.open = None;
            state.editor = None;
            // Its text is known once the files are read.
            state.wanted = file;
            self.read_definitions();
        }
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
            // A save that did not say it landed, and the disk holds what it wrote, or what is
            // in the editor: there is nothing to warn of.
            let typed = (state.editor.as_ref()).is_some_and(|editor| same(&editor.text, source));
            let sent = open.unanswered.as_ref();
            if sent.is_some_and(|(sent, _)| same(sent, source))
                || typed && (sent.is_some() || open.failure.is_some())
            {
                let overwrote = open.unanswered.take().and_then(|(_, overwrote)| overwrote);
                if typed || open.stale == overwrote {
                    open.stale = None;
                }
                open.failure = None;
                open.problems.clear();
                open.saved = true;
                source.clone_into(&mut open.base);
                source.clone_into(&mut open.seen);
            }
            if source != open.seen {
                source.clone_into(&mut open.seen);
                let dirty =
                    (state.editor.as_ref()).is_some_and(|editor| !same(&editor.text, &open.base));
                // A change that lands while a save is out is never the save's own unless it is
                // the saved text itself (`diskChange`).
                let changed = match state.out.get(&open.name) {
                    // From an earlier opening of the file, it is a change like any other to this one.
                    Some(Out::Save(saving, _, id)) if *id == open.id => saving != source,
                    _ if open.base == source => {
                        // With nothing left to save, the warning of a change that a save has
                        // since replaced is all that is left of that change.
                        if dirty {
                            open.stale = None;
                        }
                        false
                    }
                    _ if dirty => true,
                    _ => {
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
        // A delete that did not say it was done, and the file is gone.
        let gone = (state.delete_said.as_ref())
            .filter(|said| said.unanswered)
            .and_then(|said| said.at.clone())
            .filter(|at| files.file(at).is_none());
        state.files = Some(files);
        if let Some(wanted) = state.wanted.take().filter(|_| state.open.is_none()) {
            let known = |files: &Files| files.file(&wanted).is_some();
            if state.files.as_ref().is_some_and(known) {
                self.open_definition(&wanted);
            }
        }
        if let Some(at) = gone {
            // Only the file that was deleted closes, and not over what was written since.
            let at_open = (self.definition_file()).is_some_and(|open| open.name == at);
            if !(at_open && self.definition_dirty()) {
                let state = &mut self.workflows.files;
                state.delete_said = None;
                if at_open {
                    state.open = None;
                    state.editor = None;
                }
            }
        }
    }

    pub fn open_definition(&mut self, name: &str) {
        let state = &mut self.workflows.files;
        let file = state.files.as_ref().and_then(|files| files.file(name));
        let (source, draft) = match file {
            Some(file) => (file.source.clone(), file.source.clone()),
            // A file the folder does not have yet exists once it is saved.
            None => (String::new(), definitions::TEMPLATE.to_owned()),
        };
        // What was asked was about the one that was open.
        state.leave();
        state.opens += 1;
        let mut open = Open::new(name, &source);
        open.id = state.opens;
        state.open = Some(open);
        state.editor = Some(TextEdit::new(&draft));
        state.delete_said = None;
        state.naming = None;
        state.wanted = None;
        self.note_page(Page::Workflows);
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

    fn out_for_open(&self) -> Option<&Out> {
        let open = self.definition_file()?;
        self.workflows.files.out.get(&open.name)
    }

    #[must_use]
    pub fn definition_saving(&self) -> bool {
        matches!(self.out_for_open(), Some(Out::Save(..)))
    }

    #[must_use]
    pub fn definition_busy(&self) -> bool {
        self.out_for_open().is_some()
    }

    /// The files are being read: what is on disk is not known until they are.
    #[must_use]
    pub fn definitions_reading(&self) -> bool {
        self.workflows.files.reading.is_some()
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
        if self.definition_saving() {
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

    /// The open file of this opening is in front of the user.
    fn definition_in_view(&self, id: u64) -> bool {
        self.shows_page(Page::Workflows)
            && self.workflows.files.shown
            && self.definition_file().is_some_and(|open| open.id == id)
    }

    pub fn save_definition(&mut self) {
        if !self.definition_dirty() || self.definition_busy() || self.definitions_reading() {
            return;
        }
        // What the files hold is not known after a read that failed: they are read first.
        if self.definitions_error().is_some() {
            self.read_definitions();
            return;
        }
        let state = &mut self.workflows.files;
        let (Some(open), Some(editor)) = (&mut state.open, &state.editor) else {
            return;
        };
        let source = editor.text.clone();
        open.failure = None;
        open.unanswered = None;
        open.problems.clear();
        // Saving over a change on disk that was already shown is a choice.
        let overwrote = open.stale;
        let (id, name) = (open.id, open.name.clone());
        let call = Call::change(definitions::SAVE, definitions::save(&name, &source));
        state
            .out
            .insert(name.clone(), Out::Save(source.clone(), overwrote, id));
        self.call(call, move |main, answer| {
            main.workflows.files.out.remove(&name);
            let in_view = main.definition_in_view(id);
            let open = main.workflows.files.open.as_mut();
            let open = open.filter(|open| open.id == id);
            // What a person has to hear of wherever they are.
            let mut said = None;
            match answer {
                Ok(value) => {
                    let (changed, problems) = definitions::change(&value);
                    if !problems.is_empty() {
                        let title = if changed {
                            "was saved, but it does not run yet"
                        } else {
                            "was not saved"
                        };
                        let why = problems.iter().map(Problem::said).collect::<Vec<_>>();
                        said = Some((title, why.join("\n")));
                    }
                    if let Some(open) = open {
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
                }
                Err(refusal) if unanswered(&refusal) => {
                    said = Some(("may or may not have been saved", UNANSWERED.to_owned()));
                    if let Some(open) = open {
                        open.unanswered = Some((source, overwrote));
                    }
                }
                Err(refusal) => {
                    said = Some(("could not be saved", refusal.text.clone()));
                    if let Some(open) = open {
                        open.failure = Some(refusal.text);
                    }
                }
            }
            if let Some((title, why)) = said.filter(|_| !in_view) {
                main.notify(Notice::error(format!("{name} {title}")).text(why));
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
        let (id, seen) = (open.id, open.seen.clone());
        state.editor = Some(TextEdit::new(&seen));
        *open = Open::new(&open.name, &seen);
        open.id = id;
    }

    /// The name of the file whose deletion is asked about, while the page is in front.
    #[must_use]
    pub fn deleting_definition(&self) -> Option<&str> {
        let state = &self.workflows.files;
        let open = state.open.as_ref()?;
        (state.deleting && self.page() == Some(Page::Workflows)).then_some(open.name.as_str())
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
        let Some(open) = &state.open else {
            return;
        };
        let (id, name) = (open.id, open.name.clone());
        if state.out.contains_key(&name) {
            return;
        }
        state.out.insert(name.clone(), Out::Delete);
        state.delete_said = None;
        let call = Call::change(definitions::DELETE, definitions::delete(&name));
        self.call(call, move |main, answer| {
            main.workflows.files.out.remove(&name);
            let in_view = main.definition_in_view(id);
            let clean = !main.definition_dirty();
            let state = &mut main.workflows.files;
            let mut said = None;
            match answer {
                Ok(value) => {
                    let (gone, problems) = definitions::change(&value);
                    if !problems.is_empty() {
                        let why = problems.iter().map(Problem::said).collect::<Vec<_>>();
                        let title = if gone {
                            "was deleted, but what runs has not caught up"
                        } else {
                            "was not deleted"
                        };
                        said = Some((title, why.join("\n")));
                        state.delete_said = Some(Deleted {
                            at: (!gone).then(|| name.clone()),
                            problems,
                            gone,
                            unanswered: false,
                        });
                    }
                    // A draft written since in another opening of the name stays.
                    let closes = (state.open.as_ref())
                        .is_some_and(|open| open.id == id || open.name == name && clean);
                    if gone && closes {
                        state.open = None;
                        state.editor = None;
                    }
                }
                Err(refusal) if unanswered(&refusal) => {
                    said = Some(("may or may not have been deleted", UNANSWERED.to_owned()));
                    state.delete_said = Some(Deleted::unanswered(name.clone()));
                }
                Err(refusal) => {
                    said = Some(("was not deleted", refusal.text.clone()));
                    state.delete_said = Some(Deleted {
                        at: Some(name.clone()),
                        problems: vec![Problem {
                            message: refusal.text,
                            line: None,
                        }],
                        gone: false,
                        unanswered: false,
                    });
                }
            }
            if let Some((title, why)) = said.filter(|_| !in_view) {
                main.notify(Notice::error(format!("{name} {title}")).text(why));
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
        self.workflows.files.leaving.is_some() && self.page() == Some(Page::Workflows)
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
        state.wanted = None;
        if to == Leave::Runs {
            state.shown = false;
        }
        self.note_page(Page::Workflows);
    }
}
