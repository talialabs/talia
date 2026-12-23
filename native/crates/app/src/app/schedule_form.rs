//! The dialog that makes or edits a scheduled task: what is typed, what is chosen, and the save.

use crate::app::notices::Notice;
use crate::app::webhook::{Fields, Hook};
use rune::TextEdit;
use serde_json::json;
use talia_native_client::schedule_form::{self, Form, Mode, Place, Typed};
use talia_native_client::threads::{self as start, Refs};
use talia_native_client::webhook;
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Call, NOT_REACHED};

use super::Main;

/// A field of the dialog that is typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Title,
    Prompt,
    Time,
    RunAt,
    Minutes,
    Base,
    Path,
    Hook(Hook),
}

/// A list of the dialog that can be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Project,
    Model,
    Effort,
    Encoding,
    /// The test of the filter in this row.
    Test(u64),
}

pub struct Editor {
    pub form: Form,
    title: TextEdit,
    prompt: TextEdit,
    time: TextEdit,
    run_at: TextEdit,
    minutes: TextEdit,
    base: TextEdit,
    path: TextEdit,
    pub(crate) hook: Fields,
    open: Option<List>,
    /// The default branch of the form's project, once it is asked for.
    default_base: Option<String>,
    /// The number of the save that is under way.
    saving: Option<u64>,
    error: Option<String>,
}

impl Editor {
    fn new(form: Form, typed: Typed) -> Self {
        let line = |text: String| TextEdit::new(text);
        Self {
            form,
            title: line(typed.title),
            prompt: line(typed.prompt),
            time: line(typed.time),
            run_at: line(typed.run_at),
            minutes: line(typed.minutes),
            base: line(typed.base),
            path: line(typed.path),
            hook: Fields::new(typed.hook),
            open: None,
            default_base: None,
            saving: None,
            error: None,
        }
    }

    #[must_use]
    pub fn field(&self, field: Field) -> Option<&TextEdit> {
        Some(match field {
            Field::Title => &self.title,
            Field::Prompt => &self.prompt,
            Field::Time => &self.time,
            Field::RunAt => &self.run_at,
            Field::Minutes => &self.minutes,
            Field::Base => &self.base,
            Field::Path => &self.path,
            Field::Hook(hook) => return self.hook.field(hook),
        })
    }

    pub fn field_mut(&mut self, field: Field) -> Option<&mut TextEdit> {
        Some(match field {
            Field::Title => &mut self.title,
            Field::Prompt => &mut self.prompt,
            Field::Time => &mut self.time,
            Field::RunAt => &mut self.run_at,
            Field::Minutes => &mut self.minutes,
            Field::Base => &mut self.base,
            Field::Path => &mut self.path,
            Field::Hook(hook) => return self.hook.field_mut(hook),
        })
    }

    #[must_use]
    pub fn open(&self) -> Option<List> {
        self.open
    }

    #[must_use]
    pub fn default_base(&self) -> Option<&str> {
        self.default_base.as_deref()
    }

    #[must_use]
    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn typed(&self) -> Typed {
        Typed {
            title: self.title.text.to_string(),
            prompt: self.prompt.text.to_string(),
            time: self.time.text.to_string(),
            run_at: self.run_at.text.to_string(),
            minutes: self.minutes.text.to_string(),
            base: self.base.text.to_string(),
            path: self.path.text.to_string(),
            hook: self.hook.typed(),
        }
    }
}

impl Main {
    #[must_use]
    pub fn task_editor(&self) -> Option<&Editor> {
        self.scheduled.editor.as_deref()
    }

    pub fn task_editor_mut(&mut self) -> Option<&mut Editor> {
        self.scheduled.editor.as_deref_mut()
    }

    /// Whether the task that is edited is not there any more.
    #[must_use]
    pub fn edited_task_is_gone(&self) -> bool {
        let id = self.task_editor().and_then(|editor| editor.form.editing());
        id.is_some_and(|id| self.scheduled().is_some() && self.scheduled_task(id).is_none())
    }

    /// The model a task of this project starts with.
    fn task_model(&self, project: &str) -> Option<ModelSelection> {
        let project = (self.view.shell.projects.iter()).find(|one| one.id == project)?;
        let has_threads = (self.view.shell.threads.iter()).any(|row| row.project_id == project.id);
        let config = self.server_config().value();
        let defaults = start::defaults(config, &project.id, &project.workspace_root, has_threads);
        defaults.model.or(defaults.first_model)
    }

    pub fn new_task(&mut self) {
        let projects = &self.view.shell.projects;
        let current = self.thread_row().map(|row| row.project_id.clone());
        let current = current.filter(|id| projects.iter().any(|one| one.id == *id));
        let first = self.pickable_projects().first().map(|one| one.id.clone());
        let project = current.or(first).unwrap_or_default();
        let (form, typed) = Form::new(&project, self.task_model(&project));
        self.open_task_editor(form, typed);
    }

    /// Gives a task that has no model the one its project starts with: the form can be open before
    /// the server has looked at its providers. The web app reads it whenever it draws the form.
    pub(super) fn aim_new_task(&mut self) {
        let form = self.task_editor().map(|editor| &editor.form);
        let Some(form) = form.filter(|form| form.model.is_none()) else {
            return;
        };
        let model = self.task_model(&form.project);
        if let Some(editor) = self.task_editor_mut() {
            editor.form.model = model;
        }
    }

    pub fn edit_task(&mut self, id: &str) {
        let task = self.scheduled_task(id);
        if let Some((form, typed)) = task.and_then(|task| Form::edit(&task.raw)) {
            self.open_task_editor(form, typed);
        }
    }

    fn open_task_editor(&mut self, form: Form, typed: Typed) {
        self.close_task_menu();
        self.scheduled.editor = Some(Box::new(Editor::new(form, typed)));
        self.ask_task_refs();
    }

    pub fn close_task_editor(&mut self) {
        self.scheduled.editor = None;
    }

    /// Asks for the branches of the form's project, to say and use its default one.
    fn ask_task_refs(&mut self) {
        let Some(editor) = self.task_editor() else {
            return;
        };
        let project = editor.form.project.clone();
        let root = (self.view.shell.projects.iter())
            .find(|one| one.id == project)
            .map(|one| one.workspace_root.clone());
        let Some(cwd) = root else { return };
        let call = Call::read("vcs.listRefs", json!({"cwd": cwd}));
        self.call(call, move |main, answer| {
            let Some(editor) = main.task_editor_mut() else {
                return;
            };
            // A folder that is no repository has no branch to name; another project can have
            // been chosen since.
            if let (Ok(answer), true) = (answer, editor.form.project == project) {
                let refs = Refs::read(&answer);
                editor.default_base = refs.default_base().map(|one| one.name.clone());
            }
        });
    }

    pub fn toggle_task_list(&mut self, list: List) {
        if let Some(editor) = self.task_editor_mut() {
            editor.open = (editor.open != Some(list)).then_some(list);
        }
    }

    pub fn close_task_list(&mut self) {
        if let Some(editor) = self.task_editor_mut() {
            editor.open = None;
        }
    }

    pub fn choose_task_project(&mut self, project: &str) {
        let model = self.task_model(project);
        let Some(editor) = self.task_editor_mut() else {
            return;
        };
        editor.open = None;
        if editor.form.project == project {
            return;
        }
        project.clone_into(&mut editor.form.project);
        editor.default_base = None;
        editor.form.model = editor.form.model.take().or(model);
        self.ask_task_refs();
    }

    pub fn choose_task_model(&mut self, model: ModelSelection) {
        if let Some(editor) = self.task_editor_mut() {
            editor.open = None;
            editor.form.model = Some(model);
        }
    }

    pub fn choose_task_mode(&mut self, mode: Mode) {
        if let Some(editor) = self.task_editor_mut() {
            editor.form.mode = mode;
            editor.error = None;
            if mode == Mode::Webhook && editor.prompt.text.trim().is_empty() {
                editor.prompt = TextEdit::new(webhook::DEFAULT_PROMPT);
            }
        }
    }

    pub fn choose_task_place(&mut self, place: Place) {
        if let Some(editor) = self.task_editor_mut() {
            editor.form.place = place;
            editor.error = None;
        }
    }

    pub fn toggle_task_day(&mut self, day: usize) {
        if let Some(editor) = self.task_editor_mut()
            && let Some(day) = editor.form.days.get_mut(day)
        {
            *day = !*day;
        }
    }

    pub fn toggle_task_enabled(&mut self) {
        if let Some(editor) = self.task_editor_mut() {
            editor.form.enabled = !editor.form.enabled;
        }
    }

    pub fn save_task(&mut self) {
        if !self.may_operate() || self.edited_task_is_gone() {
            return;
        }
        let live = (self.task_editor())
            .and_then(|editor| editor.form.editing())
            .and_then(|id| self.scheduled_task(id))
            .map(|task| task.raw.clone());
        let Some(editor) = self
            .task_editor_mut()
            .filter(|editor| editor.saving.is_none())
        else {
            return;
        };
        let typed = editor.typed();
        let base = editor.default_base.as_deref();
        let payload = match editor.form.save(&typed, base, live.as_ref()) {
            Ok(payload) => payload,
            Err(reason) => {
                editor.error = Some(reason);
                return;
            }
        };
        self.scheduled.saves += 1;
        let save = self.scheduled.saves;
        let Some(editor) = self.task_editor_mut() else {
            return;
        };
        editor.saving = Some(save);
        editor.error = None;
        let title = payload["title"].as_str().unwrap_or_default().to_owned();
        // It can carry a signing secret.
        let call = Call::change(schedule_form::UPSERT, payload).private();
        self.call(call, move |main, answer| {
            let refused = answer.err().map(|refusal| {
                // A new task has no id yet: saved again, it would stand twice.
                if refusal.tag == NOT_REACHED {
                    "No answer came; it may have been saved. Look at the list first.".to_owned()
                } else {
                    format!("Could not save scheduled task: {}", refusal.text)
                }
            });
            match main
                .task_editor_mut()
                .filter(|one| one.saving == Some(save))
            {
                Some(editor) => match refused {
                    // The list says what was saved.
                    None => main.close_task_editor(),
                    Some(said) => {
                        editor.saving = None;
                        editor.error = Some(said);
                    }
                },
                // The dialog was closed meanwhile.
                None => {
                    if let Some(said) = refused {
                        main.notify(Notice::error(format!("\"{title}\": {said}")));
                    }
                }
            }
        });
    }
}
