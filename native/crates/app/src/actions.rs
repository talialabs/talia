//! The project's actions in the details card: the one run last as a button, all of them behind it,
//! the form of one, the question before it is deleted, and what the one that was run prints.

use std::hash::{DefaultHasher, Hash, Hasher};

use rune::{El, Icon, Key, KeyEvent, Mods, Tx, col, el, icon, row, text};
use rune_kit::{TextArea, TextInput};
use serde_json::{Value, json};
use talia_native_client::browser::{self, LocalServer};
use talia_native_client::places::actions::{self, Draft, ICONS, Offered, address, visible};
use talia_native_client::shell::ProjectAction;
use talia_native_client::{
    Action, Call, NOT_CONNECTED, NOT_REACHED, Refusal, RunView, Script, file_link,
};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::checkbox::Checkbox;
use talia_native_parts::dialog::Question;

use crate::app::action_copies::{ActionChange, There};
use crate::app::notices::Notice;
use crate::app::settings::Page;
use crate::app::{App, Main};
use crate::left::Left as _;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::pane_view;
use crate::{icons, keys, printed};

pub(crate) const NAME: &str = "action-name";
const ICON: &str = "action-icon";
const COMMAND: &str = "action-command";
const PREVIEW: &str = "action-preview-url";
/// Where this device keeps the action each project ran last.
const LAST_RUN: &str = "lastInvokedScriptByProject";
const NOT_OPENED: &str = "Could not open preview";
/// No button of a question in a page answers sooner, so that a double click cannot answer it.
pub(crate) const DOUBLE_CLICK: f64 = 0.5;

/// Why a save, a delete or an import is not made before the server's settings are known: it would
/// be made from the wrong list and would take the project's other settings with it.
const UNLOADED: &str = "The server's settings have not arrived yet; nothing was changed.";
/// The action of the form is not the one the form was opened for any more.
const GONE: &str =
    "This action was changed or removed since the form opened. Open it again to change it.";
/// What was pressed is not there as it was drawn.
const PRESSED_GONE: &str = "That action was changed or removed just now.";
/// The server of the row that was pressed is not the one that listens now.
const SERVER_CHANGED: &str = "That server changed or ended just now.";

/// The form for a new action, or for one there is.
#[derive(Default)]
pub struct Form {
    /// Which of the forms that were opened this is.
    number: u64,
    /// The project it was opened for.
    project: String,
    /// It was opened on the project's settings page, not on the details card.
    pub on_page: bool,
    pub name: rune::TextEdit,
    pub command: rune::TextEdit,
    /// It runs by itself when a thread gets a worktree, and the agent waits for it.
    pub setup: bool,
    pub wait: bool,
    pub on_settle: bool,
    pub stop_on_settle: bool,
    /// One of [`ICONS`]; empty for a new action's own.
    pub icon: String,
    /// The icons are shown to choose from.
    pub picking: bool,
    pub preview: rune::TextEdit,
    pub open_preview: bool,
    /// The action that is being changed, as it was saved when the form opened.
    pub editing: Option<Saved>,
    /// That action was changed or removed since: nothing is saved over what took its place.
    gone: bool,
    /// The user is asked whether to delete it.
    pub deleting: bool,
    saving: bool,
    /// What a press of Save found missing, or what the server said against it.
    pub problem: Option<String>,
    /// What it held when it opened.
    opened: Written,
    /// The other machines that a change could go to when it opened and ever since.
    told: Vec<There>,
}

/// What of a form the person writes or picks.
#[derive(Default, PartialEq, Eq)]
struct Written {
    words: [String; 4],
    switches: [bool; 5],
}

impl Form {
    /// Of the machines that were named, only those a change still reaches.
    pub(crate) fn keep_told(&mut self, reach: &[There]) {
        self.told
            .retain(|told| reach.iter().any(|one| one.is(told)));
    }

    fn written(&self) -> Written {
        let text = |field: &rune::TextEdit| field.text.clone();
        Written {
            words: [
                text(&self.name),
                text(&self.command),
                text(&self.preview),
                self.icon.clone(),
            ],
            switches: [
                self.setup,
                self.wait,
                self.on_settle,
                self.stop_on_settle,
                self.open_preview,
            ],
        }
    }
}

/// An action as the form found it.
#[derive(Clone)]
pub struct Saved {
    pub id: String,
    pub name: String,
    pub command: String,
}

/// The action that has this id and still this command.
fn find<'a>(listed: &'a [ProjectAction], id: &str, command: &str) -> Option<&'a ProjectAction> {
    let mut listed = listed.iter();
    listed.find(|action| action.id() == id && action.command == command)
}

/// What a change of the list was, to say what failed.
enum Change {
    /// The form of this number.
    Form(u64),
    Delete,
    Import(String),
}

/// Whose actions are shown or changed: a project, the folder its `t3.json` is read in, and the
/// list it was saved with itself. The details card has the open thread's, the settings page
/// (`page`) the project's that it shows.
struct Owner<'a> {
    project: &'a str,
    folder: &'a str,
    own: &'a [Value],
}

impl Main {
    fn owner(&self, page: bool) -> Option<Owner<'_>> {
        if page {
            if self.settings_page() != Some(Page::Projects) {
                return None;
            }
            let (_, project) = self.project_page()?;
            return Some(Owner {
                project: &project.id,
                folder: &project.workspace_root,
                own: &project.scripts,
            });
        }
        let thread = self.thread_row()?;
        Some(Owner {
            project: &thread.project_id,
            folder: &thread.cwd,
            own: &thread.actions,
        })
    }

    /// The actions of the open thread's project: those the settings give it.
    #[must_use]
    pub fn project_actions(&self) -> Vec<ProjectAction> {
        self.actions_of(false)
    }

    pub(crate) fn actions_of(&self, page: bool) -> Vec<ProjectAction> {
        self.owner(page).map_or_else(Vec::new, |owner| {
            let settings = &self.server_config().value()["settings"];
            actions::resolve(settings, owner.project, owner.own)
        })
    }

    /// Their saved entries, from which a changed list is made.
    fn written_actions(&self, page: bool) -> Vec<Value> {
        self.owner(page).map_or_else(Vec::new, |owner| {
            let settings = &self.server_config().value()["settings"];
            actions::written(settings, owner.project, owner.own)
        })
    }

    /// The ids a new action must not take.
    fn taken(&self, page: bool) -> Vec<Value> {
        let mut taken = actions::everywhere(&self.server_config().value()["settings"]);
        if page {
            taken.extend(self.action_copies.taken.iter().cloned());
        }
        taken.extend(self.written_actions(page));
        taken
    }

    /// The one of them that stands for the list.
    fn primary_action(&self, listed: &[ProjectAction]) -> Option<usize> {
        let project = &self.thread_row()?.project_id;
        let last = self.device().value(LAST_RUN);
        actions::primary(listed, last[project.as_str()].as_str())
    }

    /// Keeps which action of the project was run last, so that it stands for the list also after
    /// a restart.
    fn remember_run(&mut self, project: &str, id: &str) {
        if self.device().value(LAST_RUN)[project] == id {
            return;
        }
        self.change_preference(LAST_RUN, |mut last| {
            if !last.is_object() {
                last = json!({});
            }
            last[project] = id.into();
            last
        });
    }

    /// The port of the server that the action on the card starts.
    pub(crate) fn action_port(&self) -> Option<u16> {
        let listed = self.project_actions();
        let action = &listed[self.primary_action(&listed)?];
        address::server_port(action.preview_url()?)
    }

    /// The server of this thread that listens where the action serves.
    fn action_server(&self, action: &ProjectAction) -> Option<&LocalServer> {
        let port = address::server_port(action.preview_url()?)?;
        let thread = self.thread_id()?;
        let mut servers = self.local_servers().iter();
        servers.find(|server| server.port == port && server.of(thread))
    }

    /// The server can end a server that it found.
    fn can_stop_servers(&self) -> bool {
        self.server_config().value()["environment"]["capabilities"]["localServerStop"] == true
    }

    /// Stops the server that the row of this action showed: the process `pid` on `port`.
    pub fn stop_action_server(&mut self, id: &str, command: &str, pid: u32, port: u16) {
        if self.places.stopping {
            return;
        }
        let listed = self.project_actions();
        let server = find(&listed, id, command).and_then(|action| self.action_server(action));
        if server.is_none_or(|server| server.pid != Some(pid) || server.port != port) {
            self.notify(Notice::error("Nothing was stopped").text(SERVER_CHANGED));
            return;
        }
        self.places.stopping = true;
        self.call(browser::stop_local_server(pid, port), |main, answer| {
            main.places.stopping = false;
            if let Err(refusal) = answer {
                let why = not_stopped(&refusal);
                main.notify(Notice::error("Could not stop server").text(why));
            }
        });
    }

    /// Opens the address of the action that was run, once its command is in the terminal
    /// (`runProjectScript`): in the Browser tab, or in this machine's browser where the server
    /// has none to draw it with.
    pub fn open_run_preview(&mut self, tx: &mut Tx) {
        let typed = self.view.run.as_ref().and_then(|run| run.typed);
        let waiting = &mut self.places.preview_after;
        let Some((_, thread, written)) = waiting.take_if(|(tag, ..)| typed == Some(*tag)) else {
            return;
        };
        let url = match address::normalize(&written) {
            Ok(url) => url,
            Err(why) => {
                self.notify(Notice::error(NOT_OPENED).text(why.to_string()));
                return;
            }
        };
        if self.browser_supported() {
            let failed = |refusal: &Refusal| Notice::error(NOT_OPENED).text(refusal.text.clone());
            self.new_browser_tab_in(thread, Some(url), failed);
            return;
        }
        match address::outside(&url, &self.origin) {
            Some(url) => {
                if tx.open_url(&url).is_err() {
                    let why = format!("This link cannot be opened here: {}", visible(&url));
                    self.notify(Notice::error(NOT_OPENED).text(why));
                }
            }
            None => {
                let why = format!(
                    "{} runs on another machine, and port forwarding isn't available for it right \
                     now.",
                    browser::host(&url).unwrap_or_else(|| visible(&url))
                );
                self.notify(Notice::error("Unable to open in browser").text(why));
            }
        }
    }

    /// Runs the action that has this id and command in the open thread's folder, and opens `opens`
    /// after it: the action and the address that were on the row that was pressed, or nothing.
    pub fn run_action(&mut self, id: &str, command: &str, opens: Option<&str>) {
        let listed = self.project_actions();
        let Some(thread) = self.thread_row().cloned() else {
            return;
        };
        let found = find(&listed, id, command).filter(|action| action.opens() == opens);
        let Some(action) = found else {
            self.notify(Notice::error("Nothing was run").text(PRESSED_GONE));
            return;
        };
        let project = thread.project_id.clone();
        let stop_on_settle = action.raw["stopOnSettle"] == true;
        let found = self.terminal_for_an_action(stop_on_settle, &action.command);
        let Some((terminal, reused)) = found else {
            return;
        };
        let tag = self.places.runs + 1;
        let preview = opens.map(|url| (tag, thread.id.clone(), url.to_owned()));
        let script = Script {
            tag,
            terminal: terminal.clone(),
            reused,
            thread: thread.id.clone(),
            stop_on_settle,
            name: action.name.clone(),
            command: action.command.clone(),
            cwd: thread.cwd.clone(),
            root: thread.root.clone(),
            worktree: thread.worktree,
        };
        self.places.runs = tag;
        self.places.preview_after = preview;
        self.remember_run(&project, id);
        self.actions_open = false;
        self.act(Action::Run(script));
        self.show_action_terminal(&terminal);
    }

    /// Opens or closes the list of actions.
    pub fn toggle_actions(&mut self) {
        self.actions_open = !self.actions_open;
        if self.actions_open {
            self.read_offered(false);
        }
    }

    /// Opens the form for a new action, or puts away the one that is open.
    pub fn toggle_new_action(&mut self) {
        if !self.typed_form() && self.action_form.take().is_none() {
            self.open_form(Form::default(), false);
        }
    }

    /// Opens the form for a new action, in place of one that nothing was written into.
    pub(crate) fn new_action(&mut self) {
        self.open_form(Form::default(), false);
    }

    /// Whether the form that is shown holds something the person wrote into it. No press puts
    /// another in its place or takes it away then; it goes by Cancel, Escape or a save. The
    /// web's is a modal dialog, behind which nothing can be pressed.
    fn typed_form(&self) -> bool {
        self.current_form()
            .is_some_and(|form| form.written() != form.opened)
    }

    /// Opens the form for a new action of the project the settings page shows.
    pub fn new_page_action(&mut self) {
        self.open_form(Form::default(), true);
    }

    fn open_form(&mut self, mut form: Form, page: bool) {
        if self.typed_form() {
            self.actions_open = false;
            return;
        }
        let Some(owner) = self.owner(page) else {
            return;
        };
        form.opened = form.written();
        form.project = owner.project.to_owned();
        form.on_page = page;
        form.told = self.actions_reach(page, form.editing.is_none());
        self.places.action_forms += 1;
        form.number = self.places.action_forms;
        self.actions_open = false;
        self.action_form = Some(form);
    }

    /// Opens the form of the action that has this id and command.
    pub fn edit_action(&mut self, id: &str, command: &str) {
        self.edit_action_of(false, id, command);
    }

    pub(crate) fn edit_action_of(&mut self, page: bool, id: &str, command: &str) {
        let listed = self.actions_of(page);
        let Some(action) = find(&listed, id, command) else {
            self.notify(Notice::error("Nothing was opened").text(PRESSED_GONE));
            return;
        };
        let draft = Draft::of(action);
        let form = Form {
            name: rune::TextEdit::new(&draft.name),
            command: rune::TextEdit::new(&draft.command),
            setup: draft.setup,
            wait: draft.wait,
            on_settle: draft.on_settle,
            stop_on_settle: draft.stop_on_settle,
            icon: draft.icon,
            preview: rune::TextEdit::new(&draft.preview_url),
            open_preview: draft.open_preview,
            editing: Some(Saved {
                id: id.to_owned(),
                name: draft.name,
                command: action.command.clone(),
            }),
            ..Form::default()
        };
        self.open_form(form, page);
    }

    /// Looks after the settings or the list changed whether the action of the form is still the
    /// one it was opened for. Once it was not, it stays so: an action made anew under the same id
    /// is another one.
    pub(crate) fn follow_action_form(&mut self) {
        let shown = self.current_form();
        let Some((page, saved)) = shown
            .filter(|form| !form.saving && !form.gone)
            .and_then(|form| Some((form.on_page, form.editing.as_ref()?)))
        else {
            return;
        };
        if find(&self.actions_of(page), &saved.id, &saved.command).is_none() {
            self.lose_action();
        }
    }

    fn lose_action(&mut self) {
        if let Some(form) = &mut self.action_form {
            form.gone = true;
            form.deleting = false;
            form.problem = Some(GONE.to_owned());
        }
    }

    fn refuse_form(&mut self, why: &str) {
        if let Some(form) = &mut self.action_form {
            form.deleting = false;
            form.problem = Some(why.to_owned());
        }
    }

    /// The form, while the project it was opened for is the one shown where it was opened.
    fn current_form(&self) -> Option<&Form> {
        let form = self.action_form.as_ref()?;
        let owner = self.owner(form.on_page)?;
        (form.project == owner.project).then_some(form)
    }

    /// The form of the details card, while the project it was opened for is the open one.
    #[must_use]
    pub fn shown_form(&self) -> Option<&Form> {
        self.current_form().filter(|form| !form.on_page)
    }

    /// The form of the project's settings page.
    #[must_use]
    pub fn page_form(&self) -> Option<&Form> {
        self.current_form().filter(|form| form.on_page)
    }

    /// Saves what the form says. The form goes when the server has taken it. `targets` are the
    /// other machines that the form named: not those there are now, which nobody read.
    pub(crate) fn save_action(&mut self, targets: Vec<There>) {
        let Some(page) = self.current_form().map(|form| form.on_page) else {
            return;
        };
        if self.places.saving_actions {
            return;
        }
        let loaded = self.server_config().loaded();
        let listed = self.actions_of(page);
        let (written, taken) = (self.written_actions(page), self.taken(page));
        let adding = self
            .current_form()
            .is_some_and(|form| form.editing.is_none());
        let Some(form) = &mut self.action_form else {
            return;
        };
        let draft = Draft {
            name: form.name.text.trim().to_owned(),
            command: form.command.text.trim().to_owned(),
            setup: form.setup,
            wait: form.wait,
            on_settle: form.on_settle,
            stop_on_settle: form.stop_on_settle,
            icon: form.icon.clone(),
            preview_url: form.preview.text.trim().to_owned(),
            open_preview: form.open_preview,
        };
        form.problem = if draft.name.is_empty() {
            Some("Name is required.".to_owned())
        } else if draft.command.is_empty() {
            Some("Command is required.".to_owned())
        } else if !loaded {
            Some(UNLOADED.to_owned())
        } else if form.gone {
            Some(GONE.to_owned())
        } else {
            None
        };
        if form.problem.is_some() {
            return;
        }
        let before = match &form.editing {
            Some(saved) => match find(&listed, &saved.id, &saved.command) {
                Some(action) => action.raw.clone(),
                None => {
                    self.lose_action();
                    return;
                }
            },
            None => ProjectAction::new(&draft.name, &draft.command, &taken).raw,
        };
        form.saving = true;
        let number = form.number;
        let after = draft.over(&before);
        let list = actions::with(&written, &after);
        let shared = if adding {
            ActionChange::Add(after)
        } else {
            ActionChange::Edit { before, after }
        };
        self.save_actions(&list, Change::Form(number), page, (targets, shared));
    }

    /// Asks whether to delete the action of the form.
    pub fn ask_delete_action(&mut self) {
        if let Some(form) = &mut self.action_form
            && form.editing.is_some()
            && !form.gone
        {
            form.deleting = true;
        }
    }

    pub fn keep_action(&mut self) {
        if let Some(form) = &mut self.action_form {
            form.deleting = false;
        }
    }

    /// The user agreed to delete the action of the form, here and on the machines that the question
    /// named.
    pub(crate) fn delete_action(&mut self, targets: Vec<There>) {
        if self.places.saving_actions {
            return;
        }
        let asked = self.current_form().filter(|form| form.deleting);
        let Some((page, saved)) =
            asked.and_then(|form| Some((form.on_page, form.editing.clone()?)))
        else {
            return;
        };
        let listed = self.actions_of(page);
        if !self.server_config().loaded() {
            self.refuse_form(UNLOADED);
        } else if let Some(action) = find(&listed, &saved.id, &saved.command) {
            let shared = (targets, ActionChange::Remove(action.raw.clone()));
            let list = actions::without(&self.written_actions(page), &saved.id);
            self.action_form = None;
            self.save_actions(&list, Change::Delete, page, shared);
        } else {
            self.lose_action();
        }
    }

    /// Saves the list here and, once it is, has the change made on the machines of `shared`.
    fn save_actions(
        &mut self,
        list: &[Value],
        change: Change,
        page: bool,
        (targets, shared): (Vec<There>, ActionChange),
    ) {
        let Some(owner) = self.owner(page) else {
            return;
        };
        let project = owner.project.to_owned();
        let call = actions::save(&self.held_settings(), &project, list);
        let number = self.hold_project_entry(&project, &call.payload);
        self.places.saving_actions = true;
        self.call(call, move |main, answer| {
            main.places.saving_actions = false;
            main.release_project_entry(&project, number);
            let form = main.action_form.as_mut();
            let form = form
                .filter(|form| matches!(&change, Change::Form(number) if *number == form.number));
            match answer {
                Ok(settings) => {
                    if form.is_some() {
                        main.action_form = None;
                    }
                    main.settings_saved(settings);
                    main.share_action(targets, &shared);
                }
                Err(refusal) => {
                    let why = if refusal.tag == NOT_REACHED && refusal.text != NOT_CONNECTED {
                        "No answer from the server; the change may have been saved.".to_owned()
                    } else {
                        refusal.text
                    };
                    // The form says it where it is still there, else a line at the top.
                    if let Some(form) = form {
                        form.saving = false;
                        form.problem = Some(why);
                        return;
                    }
                    let title = match change {
                        Change::Form(_) => "Failed to save action".to_owned(),
                        Change::Delete => "Could not delete action".to_owned(),
                        Change::Import(name) => format!("Failed to import {}", visible(&name)),
                    };
                    main.notify(Notice::error(title).text(why));
                }
            }
        });
    }

    /// Reads the `t3.json` of the open thread's folder, or of the settings page's project, again.
    pub(crate) fn read_offered(&mut self, page: bool) {
        let Some(cwd) = self.owner(page).map(|owner| owner.folder.to_owned()) else {
            return;
        };
        if cwd.is_empty() {
            return;
        }
        let call: Call = file_link::read(&cwd, actions::FILE);
        self.call(call, move |main, answer| {
            let contents = answer.as_ref().ok().and_then(file_link::contents);
            // A file that is not there, or of which only the beginning came, offers nothing.
            let contents = contents.filter(|(_, cut)| !cut);
            main.places.offered_invalid = contents.is_some_and(|(text, _)| actions::invalid(text));
            let offered = contents.map_or_else(Vec::new, |(text, _)| actions::offered(text));
            main.places.offered = (cwd, offered);
        });
    }

    /// What the `t3.json` of the folder has that the project does not.
    #[must_use]
    pub fn offered_actions(&self, page: bool) -> Vec<Offered> {
        let (cwd, offered) = &self.places.offered;
        if self.owner(page).is_none_or(|owner| owner.folder != cwd) {
            return Vec::new();
        }
        let listed = self.actions_of(page);
        let new = actions::importable(offered, &listed);
        new.into_iter().cloned().collect()
    }

    /// Takes this offer into the project's actions. The file can have changed since the list was
    /// drawn, so a place in it would not do. `targets` as for [`Main::save_action`].
    pub(crate) fn import_action(&mut self, shown: &Offered, page: bool, targets: Vec<There>) {
        if self.places.saving_actions {
            return;
        }
        let offered = self.offered_actions(page);
        let Some(offer) = offered.iter().find(|offer| *offer == shown) else {
            let words = "t3.json or the project's actions changed just now.";
            self.notify(Notice::error("Nothing was imported").text(words));
            return;
        };
        if !self.server_config().loaded() {
            let title = format!("Failed to import {}", visible(&shown.name));
            self.notify(Notice::error(title).text(UNLOADED));
            return;
        }
        let new = offer.action(&self.taken(page));
        let list = actions::with(&self.written_actions(page), &new);
        let shared = (targets, ActionChange::Add(new));
        self.actions_open = false;
        self.save_actions(&list, Change::Import(offer.name.clone()), page, shared);
    }

    /// The settings page's folder has a `t3.json` that cannot be read as one.
    #[must_use]
    pub fn t3_file_invalid(&self) -> bool {
        let (cwd, _) = &self.places.offered;
        let shown = self.owner(true).is_some_and(|owner| owner.folder == cwd);
        shown && self.places.offered_invalid
    }

    fn form(&mut self) -> Option<&mut Form> {
        self.action_form.as_mut()
    }
}

/// One step out of the form that is shown: its open icons are put away first, then the form. Whether
/// there was one.
pub(crate) fn step_out(main: &mut Main, tx: &mut Tx) -> bool {
    let Some(page) = main.current_form().map(|form| form.on_page) else {
        return false;
    };
    match main.form().filter(|form| form.picking) {
        Some(form) => {
            form.picking = false;
            keyboard_to(main, tx, page, ICON);
        }
        None => leave(main, tx),
    }
    true
}

/// Puts the form away with what was typed into it. The keyboard goes back to what opened it; on the
/// card that may have been a line of the list, which closed then: to the button of the list.
fn leave(main: &mut Main, tx: &mut Tx) {
    let Some(form) = main.action_form.take() else {
        return;
    };
    let listed = main.actions_of(form.on_page);
    let edited = { form.editing.as_ref() }
        .and_then(|saved| listed.iter().position(|action| action.id() == saved.id));
    let opener = match (form.on_page, edited) {
        (true, Some(index)) => format!("edit-page-action-{index}"),
        (true, None) => "add-page-action".to_owned(),
        (false, _) if listed.is_empty() => "add-first-action".to_owned(),
        (false, _) => "actions".to_owned(),
    };
    keyboard_to(main, tx, form.on_page, &opener);
}

/// Gives the keyboard to something of the settings page, or of the card.
fn keyboard_to(main: &Main, tx: &mut Tx, page: bool, key: &str) {
    let ring = tx.by_keys();
    if page {
        tx.focus(key, ring);
    } else {
        pane_view::focus_card_now(main, tx, key, ring);
    }
}

/// Escape wherever the keyboard is in the form, also in a field, which would only let go of it.
fn escape(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key != Key::Escape || event.mods != Mods::default() {
        return false;
    }
    // One that is held down is one step.
    tx.key_repeat() || app.main_mut().is_some_and(|main| step_out(main, tx))
}

fn form_field(app: &mut App, pick: fn(&mut Form) -> &mut rune::TextEdit) -> &mut rune::TextEdit {
    app.field(|main| main.form().map(pick))
}

/// The rows of the card: the actions, the form, and the output of a run.
pub fn rows(look: &Look, main: &Main) -> Vec<El> {
    let Some(thread) = main.thread_row().filter(|thread| !thread.cwd.is_empty()) else {
        return Vec::new();
    };
    let listed = main.project_actions();
    let primary = main.primary_action(&listed);
    let mut rows = vec![head(look, main, primary.map(|at| &listed[at]))];
    if main.actions_open {
        let all = listed.iter().enumerate();
        let mut list: Vec<El> = all
            .map(|(index, action)| other(look, index, action))
            .collect();
        list.extend(offers(look, main, &main.offered_actions(false), false));
        list.push(
            entry(
                look,
                sign(look, &icons::PLUS),
                "Add project action…",
                None,
                None,
            )
            .key("add-action")
            .role("menuitem")
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.new_action();
                    pane_view::focus_card_now(main, tx, NAME, true);
                }
            }),
        );
        rows.push(
            col()
                .key("actions-list")
                .role("menu")
                .focus_group()
                .label("Choose project action")
                .children(list)
                .closes(|app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.actions_open = false;
                    }
                }),
        );
    }
    if let Some(typed) = main.shown_form() {
        rows.push(form(look, main, typed));
    }
    let run = main.view.run.as_deref();
    if let Some(run) = run.filter(|run| run.thread == thread.id) {
        rows.push(output(look, run));
    }
    rows
}

/// The actions of the repository's `t3.json` that can be taken in, with what each would run.
pub(crate) fn offers(look: &Look, main: &Main, offered: &[Offered], page: bool) -> Vec<El> {
    let heading = (!page && !offered.is_empty()).then(|| {
        row()
            .key("offered-actions")
            .h(22.0)
            .px(10.0)
            .items_center()
            .child(text("From t3.json").font(TINY).color(look.muted))
    });
    let told = main.told_of_import();
    let goes = main.action_goes("Imported", page, true, told);
    let goes = goes.filter(|_| !offered.is_empty()).map(|words| {
        let words = text(words).font(TINY).color(look.muted).wrap();
        col().key("import-goes").px(10.0).py(3.0).child(words)
    });
    let targets = main.action_targets(page, true, told);
    let entries = offered.iter().enumerate().map(|(index, offer)| {
        let targets = targets.clone();
        let shown = offer.clone();
        let mark = offer.mark();
        let spoken = spoken(&offer.name, mark);
        let opens = offer.opens();
        let mut label = format!("Import {spoken}: {}", visible(&offer.command));
        if let Some(url) = opens {
            label = format!("{label}, opens {}", visible(url));
        }
        let about = Some((offer.command.as_str(), opens));
        let drawn = sign(look, icon_of(&offer.icon));
        let import = entry(look, drawn, &offer.name, mark, about)
            .key(format!("import-action-{index}"))
            .role(if page { "button" } else { "menuitem" })
            .label(label)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.import_action(&shown, page, targets.clone());
                }
            })
            .child(text("Import").font(TINY).color(look.muted));
        pinned(offer, import)
    });
    heading.into_iter().chain(goes).chain(entries).collect()
}

/// A row that stands for this and nothing else: what it would start or change is part of its key,
/// so that a press begun on it cannot end on a row that came into its place.
pub(crate) fn pinned(parts: &(impl Hash + ?Sized), row: El) -> El {
    let mut hasher = DefaultHasher::new();
    parts.hash(&mut hasher);
    col()
        .key(format!("pinned-{:x}", hasher.finish()))
        .child(row)
}

/// A name with its mark, as it is read out.
fn spoken(name: &str, mark: Option<&str>) -> String {
    let name = visible(name);
    mark.map_or_else(|| name.clone(), |mark| format!("{name} {mark}"))
}

/// The icon an action is shown with (`ScriptIcon`).
pub(crate) fn icon_of(name: &str) -> &'static Icon {
    match name {
        "test" => &icons::FLASK,
        "lint" => &icons::LIST_CHECKS,
        "configure" => &icons::WRENCH,
        "build" => &icons::HAMMER,
        "debug" => &icons::BUG,
        _ => &icons::PLAY,
    }
}

/// The sign at the start of a row.
pub(crate) fn sign(look: &Look, drawn: &'static Icon) -> El {
    el().size(16.0, 16.0)
        .child(icon(drawn, 16.0).color(look.muted))
}

/// A row of the card that is pressed, with the command it is about under its words, and the
/// address that the press opens. The mark says when an action runs by itself, and is not cut off
/// with the words.
fn entry(
    look: &Look,
    sign: El,
    words: &str,
    mark: Option<&str>,
    about: Option<(&str, Option<&str>)>,
) -> El {
    let title = row()
        .gap(4.0)
        .min_w(0.0)
        .child(
            text(visible(words))
                .font(SMALL_MEDIUM)
                .color(look.title)
                .truncate()
                .min_w(0.0)
                .shrink(),
        )
        .children(mark.map(|mark| text(mark.to_owned()).font(SMALL).color(look.muted)));
    // All of it: what a press would start or open is not to be cut off.
    let line = |words: String| text(words).font(TINY).color(look.muted).wrap();
    let words_and_command = col()
        .grow(1.0)
        .min_w(0.0)
        .child(title)
        .children(about.map(|(command, _)| line(visible(command))))
        .children(
            about
                .and_then(|(_, opens)| opens)
                .map(|url| line(format!("Opens {}", visible(url)))),
        );
    row()
        .min_h(28.0)
        .py(if about.is_some() { 4.0 } else { 0.0 })
        .pl(10.0)
        .pr(8.0)
        .gap(10.0)
        .items_center()
        .radius(7.0)
        .role("button")
        .focusable(true)
        .label(spoken(words, mark))
        .hover_fill(look.hover)
        .child(sign)
        .child(words_and_command)
}

/// The action that stands for the list, or the way to a new one, what stops its server, and what
/// opens the list.
fn head(look: &Look, main: &Main, first: Option<&ProjectAction>) -> El {
    let server = first.and_then(|action| main.action_server(action));
    let run = match first {
        Some(action) => {
            // A dot says that its server runs.
            let drawn = sign(look, &icons::TERMINAL).children(server.map(|_| {
                el().absolute(10.0, -2.0)
                    .size(7.0, 7.0)
                    .radius(3.5)
                    .fill(look.done)
            }));
            let about = Some((action.command.as_str(), action.opens()));
            let run = entry(look, drawn, &action.name, None, about)
                .key("run-action")
                .label(format!("Run {}", spoken(&action.name, action.mark())))
                .on_press(run_press(action));
            pinned(&(action.id(), &action.command, action.opens()), run)
        }
        None => {
            let drawn = sign(look, &icons::PLUS);
            entry(look, drawn, "Add action", None, None)
                .key("add-first-action")
                .expanded(main.action_form.is_some())
                .on_press(|app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.toggle_new_action();
                        pane_view::focus_card_now(main, tx, NAME, true);
                    }
                })
        }
    };
    let stop = first
        .zip(server)
        .filter(|_| main.can_stop_servers())
        .and_then(|(action, server)| stop_button(look, main, action, server));
    let more = small("actions", "Project actions", &icons::CHEVRON_DOWN, look)
        .opens_list(main.actions_open, "actions-list", |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.actions_open = false;
            }
        })
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_actions();
            }
        });
    // Keyed, as every row here: rows above this one come when git has answered, and a press on a
    // row that is known by its place is lost then.
    row()
        .key("actions-head")
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(run))
        .children(stop)
        .child(more)
}

/// What a press on an action's row does: it runs what the row showed.
fn run_press(action: &ProjectAction) -> impl Fn(&mut App) + use<> {
    let (id, command) = (action.id().to_owned(), action.command.clone());
    let opens = action.opens().map(str::to_owned);
    move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.run_action(&id, &command, opens.as_deref());
        }
    }
}

/// Stops the server of the action on the card; none where its process is not known.
fn stop_button(
    look: &Look,
    main: &Main,
    action: &ProjectAction,
    server: &LocalServer,
) -> Option<El> {
    let (pid, port) = (server.pid?, server.port);
    let (id, command) = (action.id().to_owned(), action.command.clone());
    let name = format!("Stop {}", visible(&action.name));
    let stop = small("stop-action", &name, &icons::STOP, look)
        .disabled(main.places.stopping)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.stop_action_server(&id, &command, pid, port);
            }
        });
    Some(pinned(&(action.id(), &action.command, pid, port), stop))
}

/// Why a server was not stopped.
pub(crate) fn not_stopped(refusal: &Refusal) -> String {
    if refusal.tag == NOT_REACHED && refusal.text != NOT_CONNECTED {
        return "No answer from the server; it may have been stopped.".to_owned();
    }
    browser::not_stopped(&refusal.text).map_or_else(|| refusal.text.clone(), str::to_owned)
}

/// A button that is only a sign.
pub(crate) fn small(key: &str, name: &str, sign: &'static Icon, look: &Look) -> El {
    el().key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(name)
        .help(name)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
}

fn other(look: &Look, index: usize, action: &ProjectAction) -> El {
    let drawn = sign(look, icon_of(action.icon()));
    let about = Some((action.command.as_str(), action.opens()));
    let run = entry(look, drawn, &action.name, action.mark(), about)
        .key(format!("run-action-{index}"))
        .role("menuitem")
        .label(format!("Run {}", spoken(&action.name, action.mark())))
        .grow(1.0)
        .min_w(0.0)
        .on_press(run_press(action));
    let (id, command) = (action.id().to_owned(), action.command.clone());
    let edit = small(
        &format!("edit-action-{index}"),
        &format!("Edit {}", visible(&action.name)),
        &icons::PENCIL,
        look,
    )
    .on_press(move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.edit_action(&id, &command);
            pane_view::focus_card_now(main, tx, NAME, true);
        }
    });
    let both = row()
        .key(format!("action-row-{index}"))
        .items_center()
        .child(run)
        .child(edit);
    pinned(&(action.id(), &action.command, action.opens()), both)
}

pub(crate) fn form(look: &Look, main: &Main, typed: &Form) -> El {
    let saving = main.places.saving_actions;
    let save = {
        let targets = main.action_targets(typed.on_page, typed.editing.is_none(), &typed.told);
        move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.save_action(targets.clone());
            }
        }
    };
    let input = |edit: &rune::TextEdit,
                 key: &str,
                 label: &str,
                 hint: &str,
                 pick: fn(&mut Form) -> &mut rune::TextEdit| {
        let save = save.clone();
        TextInput::new(edit)
            .label(label)
            .placeholder(hint)
            .width(None)
            .on_edit(move |app: &mut App| form_field(app, pick))
            .on_submit(move |app: &mut App, _: &mut Tx| save(app))
            .build(&look.kit)
            .key(key.to_owned())
    };
    let check = |key: &str, label: &str, on: bool, turn: fn(&mut Form)| {
        Checkbox::new(on)
            .label(label)
            .wrap()
            .on_toggle(move |app: &mut App| {
                if let Some(form) = app.main_mut().and_then(Main::form) {
                    turn(form);
                }
            })
            .disabled(match key {
                "action-wait" => !typed.setup,
                "action-open-preview" => typed.preview.text.trim().is_empty(),
                _ => false,
            })
            .build(look.paint())
            .key(key.to_owned())
    };
    // Small: the card is narrow, and three of them stand side by side.
    let button =
        |words: &str, variant: Variant| Button::new(words).variant(variant).size(Size::Micro);
    let title = if typed.editing.is_some() {
        "Edit action"
    } else {
        "Add action"
    };
    let delete = typed.editing.is_some().then(|| {
        button("Delete", Variant::DestructiveOutline)
            .disabled(saving)
            .build(look.paint())
            .on_press(|app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.ask_delete_action();
                }
            })
            .key("delete-action")
    });
    let save_words = match (typed.saving, typed.editing.is_some()) {
        (true, _) => "Saving…",
        (false, true) => "Save changes",
        (false, false) => "Save action",
    };
    let head = col()
        .key("action-head")
        .gap(6.0)
        .child(text(title).font(SMALL_MEDIUM).color(look.title))
        // Over the first field, not beside the button: Return in a field saves too, and the button
        // may then be further down than the window shows.
        .children(
            main.action_goes("Saved", typed.on_page, typed.editing.is_none(), &typed.told)
                .map(|words| {
                    let words = text(words).font(TINY).color(look.text).wrap();
                    col().key("action-goes").child(words)
                }),
        )
        .child(text("Name").font(TINY).color(look.muted))
        .child(
            row()
                .key("action-name-row")
                .gap(6.0)
                .items_center()
                .child(icon_button(look, typed))
                .child(col().grow(1.0).min_w(0.0).child(input(
                    &typed.name,
                    NAME,
                    "Name",
                    "Test",
                    |form| &mut form.name,
                ))),
        );
    col()
        .key("action-form")
        .on_key_preview(escape)
        .px(6.0)
        .py(6.0)
        .gap(6.0)
        .child(head)
        .children(typed.picking.then(|| icon_choices(look, typed)))
        .child(text("Command").font(TINY).color(look.muted))
        .child(command_field(look, &typed.command, save.clone()))
        .child(text("Preview URL (optional)").font(TINY).color(look.muted))
        .child(input(
            &typed.preview,
            PREVIEW,
            "Preview URL (optional)",
            "http://localhost:5173",
            |form| &mut form.preview,
        ))
        .child(check(
            "action-setup",
            "Run automatically on worktree creation",
            typed.setup,
            |form| form.setup = !form.setup,
        ))
        .child(check(
            "action-wait",
            "Wait for it to finish before the agent starts",
            typed.wait,
            |form| form.wait = !form.wait,
        ))
        .child(check(
            "action-open-preview",
            "Open preview automatically when this action runs",
            typed.open_preview,
            |form| form.open_preview = !form.open_preview,
        ))
        .child(check(
            "action-on-settle",
            "Run in the thread's worktree when the thread settles",
            typed.on_settle,
            |form| form.on_settle = !form.on_settle,
        ))
        .child(check(
            "action-stop-on-settle",
            "Stop this action when the thread settles",
            typed.stop_on_settle,
            |form| form.stop_on_settle = !form.stop_on_settle,
        ))
        .children(typed.problem.as_ref().map(|words| {
            col()
                .role("alert")
                .label(words.as_str())
                .child(text(words.as_str()).font(TINY).color(look.failed).wrap())
        }))
        .child(
            row()
                .key("action-buttons")
                .gap(8.0)
                .children(delete)
                .child(el().grow(1.0))
                .child(
                    button("Cancel", Variant::Ghost)
                        .build(look.paint())
                        .on_press(|app: &mut App, tx: &mut Tx| {
                            if let Some(main) = app.main_mut() {
                                leave(main, tx);
                            }
                        })
                        .key("cancel-action"),
                )
                .child(
                    button(save_words, Variant::Default)
                        .disabled(saving)
                        .build(look.paint())
                        .on_press(save.clone())
                        .key("save-action"),
                ),
        )
}

/// The form's icon, which opens the choice of another one.
fn icon_button(look: &Look, typed: &Form) -> El {
    small(ICON, "Choose icon", icon_of(&typed.icon), look)
        .border(1.0, look.line)
        .expanded(typed.picking)
        .on_press(|app: &mut App| {
            if let Some(form) = app.main_mut().and_then(Main::form) {
                form.picking = !form.picking;
            }
        })
}

/// The icons there are, in rows of three.
fn icon_choices(look: &Look, typed: &Form) -> El {
    let chosen = if typed.icon.is_empty() {
        ICONS[0].0
    } else {
        &typed.icon
    };
    let choice = |(name, label): &(&'static str, &'static str)| {
        let (name, on) = (*name, *name == chosen);
        let cell = col()
            .key(format!("action-icon-{name}"))
            .role("button")
            .focusable(true)
            .label(*label)
            .checked(on)
            // Alike wide, whatever their words.
            .w(0.0)
            .grow(1.0)
            .py(6.0)
            .gap(4.0)
            .items_center()
            .radius(7.0)
            .border(1.0, if on { look.title } else { look.line })
            .hover_fill(look.hover)
            .child(icon(icon_of(name), 16.0).color(look.title))
            .child(text(*label).font(TINY).color(look.muted));
        cell.on_press(move |app: &mut App, tx: &mut Tx| {
            let Some(main) = app.main_mut() else { return };
            if let Some(form) = main.form() {
                name.clone_into(&mut form.icon);
                form.picking = false;
                pane_view::focus_card_now(main, tx, "action-icon", true);
            }
        })
    };
    let rows = ICONS.chunks(3).enumerate().map(|(index, three)| {
        row()
            .key(format!("action-icons-{index}"))
            .gap(6.0)
            .children(three.iter().map(choice))
    });
    col()
        .key("action-icons")
        .role("group")
        .label("Icons")
        .gap(6.0)
        .children(rows)
}

/// The command, over as many lines as it has: Return starts a new one, and Cmd or Ctrl with it
/// saves.
fn command_field(look: &Look, command: &rune::TextEdit, save: impl Fn(&mut App) + 'static) -> El {
    TextArea::new(command)
        .label("Command")
        .placeholder("bun test")
        .width(None)
        .auto_grow(1, 8)
        .return_inserts_newline(true)
        .on_edit(|app: &mut App| form_field(app, |form| &mut form.command))
        .on_submit(move |app: &mut App, _: &mut Tx| save(app))
        .build(&look.kit)
        .key(COMMAND)
}

/// What the user is asked before an action goes.
pub fn question(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let asked = main.current_form().filter(|form| form.deleting);
    let Some((form, saved)) = asked.and_then(|form| Some((form, form.editing.as_ref()?))) else {
        return;
    };
    let goes = main.action_goes("Deleted", form.on_page, false, &form.told);
    let targets = main.action_targets(form.on_page, false, &form.told);
    let look = &app.look(dark);
    let title = format!("Delete action \"{}\"?", visible(&saved.name));
    let keep = |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.keep_action();
        }
    };
    let delete = move |app: &mut App, _: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.delete_action(targets.clone());
        }
    };
    let delete = keys::act("confirm-delete-action", "Delete action", delete)
        .variant(Variant::DestructiveOutline);
    // On the machines that share it too.
    let goes = goes.map(|words| {
        let words = text(words).font(SMALL.lh(18.0)).color(look.text).wrap();
        col().key("delete-goes").child(words)
    });
    let no = ("keep-action", "Cancel");
    layer.push(
        Question::new("action-over", "action-question", title, keep, no)
            .declines(keys::meant_for(Main::keep_action))
            .words("This action cannot be undone.")
            .body(goes)
            .act(delete)
            .build(look.paint()),
    );
}

/// What the run prints, under its name.
fn output(look: &Look, run: &RunView) -> El {
    let state = if run.detail.running {
        "Terminal"
    } else {
        "Ended"
    };
    let close = el()
        .key("close-run")
        .role("button")
        .focusable(true)
        .label("Dismiss output")
        .help("Dismiss output")
        .size(20.0, 20.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.act(Action::CloseRun);
            }
        })
        .child(icon(&icons::CLOSE, 12.0).color(look.muted));
    let head = row()
        .h(24.0)
        .gap(6.0)
        .items_center()
        .child(text(visible(&run.name)).font(TINY_MEDIUM).color(look.title))
        .child(text(state).font(TINY).color(look.muted).grow(1.0))
        .child(close);
    col()
        .key("run-output")
        .role("group")
        .label(format!("Output of {}", visible(&run.name)))
        .px(10.0)
        .pb(6.0)
        .gap(4.0)
        .child(head)
        .children(printed::printed(look, Some(&run.detail)))
}
