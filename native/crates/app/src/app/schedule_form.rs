//! The dialog that makes or edits a scheduled task: what is typed, what is chosen, and the save.

use crate::app::notices::Notice;
use crate::app::webhook::{Fields, Hook};
use rune::TextEdit;
use rune_kit::ComboboxState;
use serde_json::json;
use talia_native_client::connection::State as Connection;
use talia_native_client::schedule_form::{self, Form, Mode, Place, Runs, Typed};
use talia_native_client::spread;
use talia_native_client::threads::Refs;
use talia_native_client::webhook;
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Call, NOT_REACHED};

use super::{App, Main, Screen};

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
    Gate,
    Hook(Hook),
}

/// A list of the dialog that can be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Project,
    Runs,
    Delivery,
    Encoding,
    Machine,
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
    gate: TextEdit,
    pub(crate) hook: Fields,
    /// The list of threads, which is searched: open or closed, and what is typed into it.
    pub(crate) thread_search: ComboboxState,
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
            gate: line(typed.gate),
            hook: Fields::new(typed.hook),
            thread_search: ComboboxState::default(),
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
            Field::Gate => &self.gate,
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
            Field::Gate => &mut self.gate,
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
            gate: self.gate.text.to_string(),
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

    /// The model that the form shows and saves: what was chosen, or what its project starts with
    /// where nobody chose or the account of that is off for the project. The server refuses every
    /// run on such an account.
    #[must_use]
    pub fn form_model(&self) -> Option<ModelSelection> {
        let form = &self.task_editor()?.form;
        let config = self.server_config().value();
        let chosen = form.model.as_ref();
        { chosen.filter(|one| spread::offers(config, &form.project, &one.instance_id)) }
            .cloned()
            .or_else(|| schedule_form::first_choice(config, &form.project))
    }

    /// The project a new task starts with: the open thread's, or else the first.
    fn new_task_project(&self) -> String {
        let projects = &self.view.shell.projects;
        // The project the page is about, where it is about one.
        let chosen = self.settings_scope().map(str::to_owned);
        if let Some(chosen) = chosen.filter(|id| projects.iter().any(|one| one.id == *id)) {
            return chosen;
        }
        let current = self.thread_row().map(|row| row.project_id.clone());
        let current = current.filter(|id| projects.iter().any(|one| one.id == *id));
        let first = self.pickable_projects().first().map(|one| one.id.clone());
        current.or(first).unwrap_or_default()
    }

    pub fn new_task(&mut self) {
        let project = self.new_task_project();
        let (form, typed) = Form::new(&project);
        self.open_task_editor(form, typed);
    }

    pub fn new_task_from(&mut self, template: &schedule_form::Template) {
        let project = self.new_task_project();
        let (form, typed) = Form::from_template(&project, template);
        self.open_task_editor(form, typed);
    }

    pub fn edit_task(&mut self, id: &str) {
        let task = self.scheduled_task(id);
        if let Some((form, typed)) = task.and_then(|task| Form::edit(&task.raw)) {
            self.open_task_editor(form, typed);
        }
    }

    fn open_task_editor(&mut self, mut form: Form, typed: Typed) {
        form.offers_runs = self.task_capability("scheduledTaskThreadModes");
        form.offers_gate = self.task_capability("scheduledTaskGateScripts");
        self.close_choice();
        self.close_task_menu();
        self.scheduled.editor = Some(Box::new(Editor::new(form, typed)));
        self.ask_task_refs();
    }

    pub fn close_task_editor(&mut self) {
        self.close_choice();
        self.scheduled.editor = None;
    }

    /// "Cancel", or Escape: not while a save is under way, whose answer the dialog is to show.
    pub fn dismiss_task_editor(&mut self) {
        if !self.task_editor().is_some_and(Editor::saving) {
            self.close_task_editor();
        }
    }

    /// Takes a dialog with it that another server is to have: a new task's, which no save is
    /// under way for. A task that exists stays with its server.
    fn take_new_task(&mut self) -> Option<Box<Editor>> {
        self.close_choice();
        self.scheduled
            .editor
            .take_if(|editor| editor.form.editing().is_none() && !editor.saving())
    }

    /// The dialog that another server had. What was typed stays; what named something of that
    /// server is this one's from now on.
    fn give_new_task(&mut self, mut editor: Box<Editor>, chosen: Option<String>) {
        let project = chosen.unwrap_or_else(|| self.new_task_project());
        editor.form.model = None;
        editor.form.unbind();
        editor.form.offers_runs = self.task_capability("scheduledTaskThreadModes");
        editor.form.offers_gate = self.task_capability("scheduledTaskGateScripts");
        if !editor.form.offers_runs {
            editor.form.choose_runs(Runs::NewThread);
        }
        editor.form.project = project;
        editor.base = TextEdit::new(String::new());
        editor.path = TextEdit::new(String::new());
        editor.default_base = None;
        editor.thread_search = ComboboxState::default();
        editor.open = None;
        editor.error = None;
        self.scheduled.editor = Some(editor);
        self.ask_task_refs();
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
        let Some(editor) = self.task_editor_mut() else {
            return;
        };
        editor.open = None;
        if editor.form.project == project {
            return;
        }
        editor.form.choose_project(project);
        editor.default_base = None;
        self.ask_task_refs();
    }

    /// The one that is shown already is no choice: what the project starts with stays that, also
    /// when another project is chosen.
    pub fn choose_task_model(&mut self, model: ModelSelection) {
        let shown = self.form_model().is_some_and(|shown| shown == model);
        if let Some(editor) = self.task_editor_mut() {
            editor.open = None;
            if !shown {
                editor.form.model = Some(model);
            }
        }
    }

    /// The server can do this with scheduled tasks.
    pub(crate) fn task_capability(&self, name: &str) -> bool {
        self.server_config().value()["environment"]["capabilities"][name] == true
    }

    pub fn choose_task_runs(&mut self, runs: Runs) {
        if let Some(editor) = self.task_editor_mut() {
            editor.open = None;
            editor.form.choose_runs(runs);
        }
    }

    pub fn choose_task_thread(&mut self, thread: &str) {
        if let Some(editor) = self.task_editor_mut() {
            editor.open = None;
            editor.form.thread = Some(thread.to_owned());
        }
    }

    pub fn choose_task_delivery(&mut self, steers: bool) {
        if let Some(editor) = self.task_editor_mut() {
            editor.open = None;
            editor.form.steers = steers;
        }
    }

    pub fn choose_task_mode(&mut self, mode: Mode) {
        if let Some(editor) = self.task_editor_mut() {
            let was = std::mem::replace(&mut editor.form.mode, mode);
            editor.error = None;
            if mode == Mode::Webhook && editor.prompt.text.trim().is_empty() {
                editor.prompt = TextEdit::new(webhook::DEFAULT_PROMPT);
            } else if was == Mode::Webhook
                && mode != Mode::Webhook
                && editor.prompt.text == webhook::DEFAULT_PROMPT
            {
                // Nobody wrote it, and without a webhook it asks for nothing.
                editor.prompt = TextEdit::default();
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
        // Return saves too, so the connection is looked at here and not only at the button.
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        if !connected || !self.may_operate() || self.edited_task_is_gone() {
            return;
        }
        let live = (self.task_editor())
            .and_then(|editor| editor.form.editing())
            .and_then(|id| self.scheduled_task(id))
            .map(|task| task.raw.clone());
        let model = self.form_model();
        let Some(editor) = self
            .task_editor_mut()
            .filter(|editor| editor.saving.is_none())
        else {
            return;
        };
        let form = Form {
            model,
            ..editor.form.clone()
        };
        let typed = editor.typed();
        let base = editor.default_base.as_deref();
        let payload = match form.save(&typed, base, live.as_ref()) {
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

/// A machine that a new task can be given to.
pub(crate) struct TaskMachine {
    pub environment: String,
    pub label: String,
}

impl App {
    /// The machines of "Runs on" (`connectedEnvironments`): the one that is shown, and every
    /// other one that is connected. With a project chosen over the page, those that have it.
    pub(crate) fn task_machines(&self, main: &Main) -> Vec<TaskMachine> {
        let shown = self.shown_server();
        let scope = self.scheduled_scope();
        let has = |environment: &str| {
            let has = |all: &Vec<(String, String)>| all.iter().any(|(id, _)| id == environment);
            scope.as_ref().is_none_or(has)
        };
        let known = self.machines.known.iter().filter_map(|known| {
            let environment = known.environment_id.as_str();
            if environment != shown && !has(environment) {
                return None;
            }
            let screen = if environment == shown {
                main
            } else {
                let there = self.screen_of(environment)?;
                let connected = matches!(there.view.connection, Connection::Connected { .. });
                connected.then_some(there)?
            };
            Some(TaskMachine {
                environment: environment.to_owned(),
                label: self.machine_name(environment, screen),
            })
        });
        known.collect()
    }

    /// Gives the dialog of a new task to another machine, so that everything it offers and the save
    /// are that machine's. The page under it stays.
    pub(crate) fn move_new_task(&mut self, environment: &str) {
        if self.fronted() == environment {
            return;
        }
        // The project the page is about, as the other machine has it.
        let chosen = self.scheduled_scope().and_then(|scope| {
            let there = scope.into_iter().find(|(server, _)| server == environment);
            there.map(|(_, project)| project)
        });
        let Some(editor) = self.main_mut().and_then(Main::take_new_task) else {
            return;
        };
        match self.screen_of_mut(environment) {
            Some(there) => there.give_new_task(editor, chosen),
            None => {
                if let Some(main) = self.main_mut() {
                    main.scheduled.editor = Some(editor);
                }
            }
        }
    }
}

impl App {
    /// What the search of the thread list of `server`'s dialog writes. Its rows are made while the
    /// window is laid out, after the page has given its handlers their machine, so the server is
    /// named here.
    pub(crate) fn thread_search(&mut self, server: &str) -> &mut ComboboxState {
        crate::pane_view::routed();
        let front = server == self.shown_server();
        let main = match &mut self.screen {
            Screen::Main(main) if front => Some(&mut **main),
            _ => self.machines.parked_main(server),
        };
        match main.and_then(Main::task_editor_mut) {
            Some(editor) => &mut editor.thread_search,
            None => &mut self.no_search,
        }
    }
}
