//! What the message field holds besides its text, per thread: pictures, what was chosen for the
//! next message, and the messages that wait.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use talia_native_client::catalog::{self, Catalog};
use talia_native_client::client::Action;
use talia_native_client::effort_button::{self, Typed};
use talia_native_client::send::Picture;
use talia_native_client::shell::{Access, ShellView, ThreadRow};
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Call, Refusal, account, commands, commits, many, preferences, spread};

use crate::app::model_picker::Whose;
use crate::app::notices::Notice;
use crate::app::threads::Took;
use crate::app::{Main, attached_words};

/// The list that is open under the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Model,
    Options,
    Access,
    Branch,
    /// Checkout or new worktree, of a started thread without a message.
    Workspace,
}

/// Goes with the next message; the thread then has it.
#[derive(Clone, Default)]
pub(crate) struct Chosen {
    pub(crate) model: Option<ModelSelection>,
    pub(crate) access: Option<&'static str>,
    pub(crate) save: Save,
}

/// How far the model just chosen is on its way to the thread. The thread has another model of its
/// account at once, for every window (`useApplyThreadModelPick`); another account is only gone
/// over to with a message.
#[derive(Clone, Default)]
pub(crate) enum Save {
    /// It goes with the next message.
    #[default]
    Not,
    /// The server was told, in this command.
    UnderWay(String),
    /// It is the thread's from this place in the server's events on.
    Since(i64),
}

#[derive(Default)]
pub struct Field {
    pub(crate) coming: crate::app::settings_chat::Coming,
    pub(crate) pictures: HashMap<String, Vec<Picture>>,
    /// Attachments that went with their chips, for an undo.
    pub(crate) gone: Vec<attached_words::Gone>,
    pub(crate) chosen: HashMap<String, Chosen>,
    /// The record of the answer that a thread's next message replies to.
    pub(crate) replies: HashMap<String, serde_json::Value>,
}

pub(crate) fn mode(access: Access) -> &'static str {
    match access {
        Access::Full => "full-access",
        Access::Auto => "auto",
        Access::Edits => "auto-accept-edits",
        Access::Supervised => "approval-required",
    }
}

/// The mode of this name.
pub(crate) fn known_mode(name: &str) -> Option<&'static str> {
    let all = [
        Access::Full,
        Access::Auto,
        Access::Edits,
        Access::Supervised,
    ];
    all.map(mode).into_iter().find(|one| *one == name)
}

impl Field {
    /// Drops what the threads have by now. Until then a choice stays in the field and goes with
    /// every message: one that did not arrive must not leave the next with more access than was
    /// chosen.
    pub(crate) fn settle(&mut self, shell: &ShellView) {
        // A copy from disk can be older than what was chosen.
        if shell.copied {
            return;
        }
        self.chosen.retain(|thread, chosen| {
            if let Some(row) = shell.thread(thread) {
                chosen.access = chosen.access.filter(|one| *one != mode(row.access));
                let model = chosen.model.as_ref();
                let there = match &chosen.save {
                    Save::Not => model.is_none_or(|one| catalog::same(one, &row.selection)),
                    Save::UnderWay(_) => false,
                    // Whatever the thread has now is newer, also what another window chose.
                    Save::Since(place) => shell.sequence >= Some(*place),
                };
                if there {
                    chosen.model = None;
                    chosen.save = Save::Not;
                }
            }
            chosen.access.is_some() || chosen.model.is_some()
        });
    }

    /// The connection that would have answered is gone: what was being saved goes with the next
    /// message, unless the thread turns out to have it.
    pub(crate) fn unanswered(&mut self) {
        for chosen in self.chosen.values_mut() {
            if matches!(chosen.save, Save::UnderWay(_)) {
                chosen.save = Save::Not;
            }
        }
    }

    /// What is chosen for `from`'s next message goes for `to`'s too, a side chat of it.
    pub(crate) fn carry_choice(&mut self, from: &str, to: &str) {
        if let Some(chosen) = self.chosen.get(from) {
            let chosen = Chosen {
                save: Save::Not,
                ..chosen.clone()
            };
            self.chosen.insert(to.to_owned(), chosen);
        }
    }

    /// What was chosen before the app was closed, as it was written then.
    pub(crate) fn restore(
        &mut self,
        thread: &str,
        model: Option<serde_json::Value>,
        access: Option<&str>,
    ) {
        let model = model.and_then(|model| serde_json::from_value(model).ok());
        let access = access.and_then(known_mode);
        if model.is_some() || access.is_some() {
            let save = Save::Not;
            let chosen = Chosen {
                model,
                access,
                save,
            };
            self.chosen.insert(thread.to_owned(), chosen);
        }
    }

    /// The new thread was started with these. What was picked then is kept as it went, until the
    /// list says that the thread has it ([`Field::settle`]); what was picked since goes with the
    /// next message.
    pub(crate) fn launched_with(&mut self, thread: &str, took: Took) {
        let Some(chosen) = self.chosen.get_mut(thread) else {
            return;
        };
        if chosen.model.is_some() && chosen.model == took.picked.model {
            chosen.model = Some(took.model);
        }
        if chosen.access.is_some() && chosen.access == took.picked.access {
            chosen.access = Some(took.access);
        }
    }

    /// Drops what was chosen for a thread that has it by now.
    pub(crate) fn forget(&mut self, thread: &str) {
        self.chosen.remove(thread);
        self.replies.remove(thread);
    }

    pub(crate) fn take(&mut self, thread: &str) -> Vec<Picture> {
        self.pictures.remove(thread).unwrap_or_default()
    }

    /// Puts back what did not arrive, before what was added since.
    pub(crate) fn give_back(&mut self, thread: &str, mut pictures: Vec<Picture>) {
        if pictures.is_empty() {
            return;
        }
        let kept = self.pictures.entry(thread.to_owned()).or_default();
        pictures.append(kept);
        *kept = pictures;
    }
}

impl Main {
    #[must_use]
    pub fn pictures(&self) -> &[Picture] {
        self.thread_id().map_or(&[], |id| self.pictures_for(id))
    }

    #[must_use]
    pub fn pictures_for(&self, thread: &str) -> &[Picture] {
        let kept = self.field.pictures.get(thread);
        kept.map_or(&[], Vec::as_slice)
    }

    /// What a picture of some message being written says about its window.
    pub(crate) fn draft_source(&self, bytes: &Arc<[u8]>) -> Option<&Value> {
        let all = self.field.pictures.values().flatten();
        let mut found = all.filter(|one| Arc::ptr_eq(&one.bytes, bytes));
        found.find_map(|one| one.source.as_deref())
    }

    pub fn attach(&mut self, picture: Picture) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.attach_to(&thread, picture);
        }
    }

    pub fn attach_to(&mut self, thread: &str, picture: Picture) {
        let bytes = picture.bytes.to_vec();
        self.take_picture(thread, &picture.name, bytes, picture.source);
    }

    /// The picture is ready: it is shown with the message and goes with it. With a `place` it
    /// stands in the words, behind those.
    pub(super) fn put_picture(&mut self, thread: &str, picture: Picture, place: Option<&str>) {
        let picture = self.name_picture(picture);
        self.make_thumbnail(&picture);
        let kept = self.field.pictures.entry(thread.to_owned()).or_default();
        kept.push(picture.clone());
        self.place_picture(thread, &picture, place);
    }

    /// Puts another picture in the place of the one with these bytes, in the message of `thread`
    /// alone: another message may have the same one. False when that message has it no longer.
    pub fn replace_picture(&mut self, thread: &str, old: &Arc<[u8]>, picture: Picture) -> bool {
        let is_old = |one: &Picture| Arc::ptr_eq(&one.bytes, old);
        if !self.pictures_for(thread).iter().any(is_old) {
            return false;
        }
        self.make_thumbnail(&picture);
        let kept = self.field.pictures.entry(thread.to_owned()).or_default();
        if let Some(slot) = kept.iter_mut().find(|one| is_old(one)) {
            // Drawn on, it is still a picture of that window.
            let source = slot.source.take().or_else(|| picture.source.clone());
            let id = std::mem::take(&mut slot.id);
            *slot = Picture {
                id,
                source,
                ..picture
            };
            attached_words::note_all(std::slice::from_ref(slot), &[]);
        }
        true
    }

    /// Takes dropped or chosen files. Every one that is refused is named, not only the last.
    pub fn attach_files(&mut self, paths: &[PathBuf]) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.attach_files_to(&thread, paths);
        }
    }

    pub fn attach_files_to(&mut self, thread: &str, paths: &[PathBuf]) {
        let earlier = self.notice.take();
        let mut said: Vec<String> = Vec::new();
        for path in paths {
            self.attach_path(thread, path);
            // Several beyond the most there may be are told so once.
            if let Some(words) = self.notice.take()
                && !said.contains(&words)
            {
                said.push(words);
            }
        }
        self.notice = if said.is_empty() {
            earlier
        } else {
            Some(said.join("\n"))
        };
    }

    pub fn detach(&mut self, thread: &str, index: usize) {
        if self.take_out_picture(thread, index) {
            return;
        }
        if let Some(kept) = self.field.pictures.get_mut(thread)
            && index < kept.len()
        {
            kept.remove(index);
        }
    }

    /// Takes a queued message away, or with `steer` puts it into the turn that runs.
    pub fn queued(&mut self, side: Option<&str>, run: &str, steer: bool) {
        let Some(thread) = self.view_of(side) else {
            return;
        };
        let running = thread
            .runs
            .iter()
            .rfind(|run| run.status == talia_native_client::thread::RunStatus::Running);
        let into = running.map(|run| run.id.clone());
        if steer && into.is_none() {
            return;
        }
        let action = Action::Queued {
            thread: thread.id.clone(),
            run: run.to_owned(),
            into: into.filter(|_| steer),
        };
        self.act(action);
    }

    #[must_use]
    pub fn catalog(&self) -> &Catalog {
        &self.view.catalog
    }

    #[must_use]
    pub fn menu(&self) -> Option<Menu> {
        self.menu
    }

    /// The side chat whose field the open list belongs to.
    #[must_use]
    pub fn menu_of(&self) -> Option<&str> {
        self.menu.and(self.menu_of.as_deref())
    }

    /// The thread the open list chooses for.
    pub(crate) fn menu_row(&self) -> Option<&ThreadRow> {
        self.field_row(self.menu_of())
    }

    /// The side chat `side`, or else the open thread.
    pub(crate) fn field_row(&self, side: Option<&str>) -> Option<&ThreadRow> {
        match side {
            Some(side) => self.view.shell.thread(side).map(|row| &**row),
            None => self.thread_row(),
        }
    }

    /// The line of the open list the keyboard is on.
    pub(crate) fn line_focused(&self) -> Option<&str> {
        self.line_focused.as_deref()
    }

    /// The keyboard came to the line `key` of the open list, or left it.
    pub(crate) fn line_focus(&mut self, key: &str, on: bool) {
        if on {
            self.line_focused = Some(key.to_owned());
        } else if self.line_focused() == Some(key) {
            self.line_focused = None;
        }
    }

    /// Opens a list, or closes it if it is the one that is open.
    pub fn open_menu(&mut self, menu: Menu) {
        self.open_menu_of(None, menu);
    }

    /// The same from the field of a side chat: what is chosen there is that chat's.
    pub fn open_menu_of(&mut self, side: Option<&str>, menu: Menu) {
        if menu == Menu::Branch && side.is_none() && self.branch_waits().is_some() {
            return;
        }
        let same = self.menu == Some(menu) && self.menu_of.as_deref() == side;
        self.menu = (!same).then_some(menu);
        self.menu_of = side.map(str::to_owned);
        self.menu_under = false;
        self.line_focused = None;
        if self.menu == Some(Menu::Model) {
            self.start_model_list(Whose::Message);
        }
        if self.menu == Some(Menu::Branch)
            && let Some(row) = self.menu_row()
        {
            let (cwd, root) = (row.cwd.clone(), row.root.clone());
            // The search is the new-thread screen's too, so its list closes.
            self.threads.menu = None;
            self.clear_ref_search();
            self.ask_ref_rights();
            // Which worktree is the project's own checkout, for where a ref of another leads.
            self.ask_folder(root);
            self.act(Action::Branches { cwd });
        }
    }

    /// Settings › Appearance › Composer context, of a thread that has started or is being started.
    #[must_use]
    pub(crate) fn keeps_context(&self) -> bool {
        self.device().on(preferences::COMPOSER_CONTEXT)
            && self.draft_page().is_none()
            && self.thread_id().is_some()
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    /// The branch to show and switch from: what its folder has checked out, else the thread's.
    /// None for a folder that has no branches.
    #[must_use]
    pub fn branch(&self) -> Option<&str> {
        self.branch_of(self.thread_row()?)
    }

    /// The same for a thread that works in the pane's folder: its own, or a side chat of it.
    pub(crate) fn branch_of<'a>(&'a self, thread: &'a ThreadRow) -> Option<&'a str> {
        // Not yet that of the folder: a new worktree is not there.
        if let Some(from) = self.starts_from(thread) {
            return Some(from);
        }
        // What is known of a checkout is of the pane's thread's folder alone.
        let here = self.thread_row().is_some_and(|row| row.cwd == thread.cwd);
        let checkout = self.own_changes();
        let checkout = checkout.filter(|checkout| here && checkout.cwd == thread.cwd);
        // As the web app (`resolveBranchToolbarValue`): what is checked out counts, and the
        // thread's own branch only until that is known.
        match checkout {
            Some(checkout) => Some(checkout.branch.as_deref().unwrap_or("Branch")),
            None => thread.branch.as_deref(),
        }
    }

    /// The model and options of the next message.
    #[must_use]
    pub fn selection(&self) -> Option<Cow<'_, ModelSelection>> {
        self.thread_row().map(|row| self.selection_of(row))
    }

    /// The same for the thread the open list chooses for.
    #[must_use]
    pub(crate) fn menu_selection(&self) -> Option<Cow<'_, ModelSelection>> {
        self.menu_row().map(|row| self.selection_of(row))
    }

    /// What is chosen, else what the thread runs on. In the place of a model that its account no
    /// longer lists stands the one that takes over, which the next message then goes to; and so
    /// with an account that the machine no longer has, or that is turned off.
    pub(crate) fn selection_of<'a>(&'a self, row: &'a ThreadRow) -> Cow<'a, ModelSelection> {
        let chosen = self.field.chosen.get(&row.id);
        let model = chosen.and_then(|one| one.model.as_ref());
        let model = model.unwrap_or(&row.selection);
        if let Some(moved) = self.moved(row, model) {
            return Cow::Owned(moved);
        }
        let own = model.instance_id == row.selection.instance_id
            && model.model == row.selection.model
            && self.view.shell.thread(&row.id).is_some();
        self.catalog().taken(model, own)
    }

    /// What takes the place of the `wanted` model where its account cannot be used. None where it
    /// can, or where nothing may take its place: the server then says so.
    fn moved(&self, row: &ThreadRow, wanted: &ModelSelection) -> Option<ModelSelection> {
        let config = self.server_config().value();
        let project = &row.project_id;
        if wanted.instance_id.is_empty() || spread::offers(config, project, &wanted.instance_id) {
            return None;
        }
        let own = &row.selection;
        let opened = self.thread().filter(|thread| thread.id == row.id);
        let opened = opened.or_else(|| self.side_chat(&row.id)?.view());
        let begun = self.view.shell.thread(&row.id).is_some()
            && (row.run.requested.is_some()
                || opened.is_some_and(|thread| !thread.items.is_empty()));
        // Else the conversation is handed over, as where a person picks another program.
        let bound = begun && !opened.is_some_and(|thread| thread.origins.hands_over);
        let bound = bound.then(|| account::Bound {
            own: &own.instance_id,
            driver: opened.and_then(|thread| thread.origins.driver.as_deref()),
        });
        let usual = talia_native_client::threads::configured_model(config, project);
        let usual = usual.as_ref().map_or("", |one| one.instance_id.as_str());
        let accounts = [&wanted.instance_id, &own.instance_id, usual];
        let to = account::taken(config, project, &accounts, bound)?;
        let catalog = self.catalog();
        // A pick for an account that is gone, or of another program, says nothing here any more;
        // the thread's own model does.
        if catalog.of_one_program(&wanted.instance_id, to) {
            catalog.moved(wanted, to)
        } else if to == own.instance_id {
            Some(catalog.taken(own, begun).into_owned())
        } else {
            catalog.moved(own, to)
        }
    }

    /// The same as it is sent: with its options as the model takes them now.
    pub(crate) fn sent_selection(&self, row: &ThreadRow) -> ModelSelection {
        self.as_sent(self.selection_of(row).into_owned())
    }

    fn as_sent(&self, model: ModelSelection) -> ModelSelection {
        let options = many::dispatched(self.server_config().value(), &model);
        let sent = options.map(|options| ModelSelection {
            options,
            ..model.clone()
        });
        sent.filter(|sent| !catalog::same(sent, &model))
            .unwrap_or(model)
    }

    /// The access mode of the next message.
    #[must_use]
    pub fn access(&self) -> Option<&'static str> {
        self.thread_row().map(|row| self.access_of(row))
    }

    /// The chosen mode, or the thread's; the nearest the chosen model's provider takes when it
    /// does not take that one (`resolveCompatibleRuntimeMode`).
    pub(crate) fn access_of(&self, row: &ThreadRow) -> &'static str {
        let chosen = self.field.chosen.get(&row.id);
        let wanted = chosen.and_then(|one| one.access);
        let wanted = wanted.unwrap_or(mode(row.access));
        // Several models take what any of their providers takes; each thread narrows it.
        if let Some(several) = self.several_of(&row.id) {
            return many::access(self.server_config().value(), several, wanted).1;
        }
        self.access_on(row, &self.selection_of(row).instance_id)
    }

    /// What was picked, else what the thread has now, as this account takes it.
    fn access_on(&self, row: &ThreadRow, instance: &str) -> &'static str {
        let chosen = self.field.chosen.get(&row.id);
        let wanted = chosen.and_then(|one| one.access);
        let wanted = wanted.unwrap_or(mode(row.access));
        match self.catalog().provider(instance) {
            Some(provider) if !provider.modes.contains(&wanted) => {
                provider.modes.first().copied().unwrap_or(wanted)
            }
            _ => wanted,
        }
    }

    /// What goes along with a message: always the model it is written for, as the web app's do. One
    /// that names none runs on what the thread has by the time its turn comes, which may have been
    /// changed for the messages after it. The mode, where it differs from the thread's.
    pub(crate) fn take_changes(
        &mut self,
        row: Option<&ThreadRow>,
    ) -> (Option<serde_json::Value>, Option<&'static str>) {
        let access = row.map(|row| (self.access_of(row), mode(row.access)));
        let model = row.map(|row| self.sent_selection(row));
        self.take_these(row, model, access)
    }

    /// The same for a message of a thread that was left, whose field showed `model` last. The
    /// access is that of now: the thread may have been given less of it since.
    pub(crate) fn take_changes_left(
        &mut self,
        row: &ThreadRow,
        model: Option<ModelSelection>,
    ) -> (Option<serde_json::Value>, Option<&'static str>) {
        let model = model.unwrap_or_else(|| self.sent_selection(row));
        let access = self.access_on(row, &model.instance_id);
        self.take_these(Some(row), Some(model), Some((access, mode(row.access))))
    }

    fn take_these(
        &mut self,
        row: Option<&ThreadRow>,
        model: Option<ModelSelection>,
        access: Option<(&'static str, &'static str)>,
    ) -> (Option<serde_json::Value>, Option<&'static str>) {
        let model = model.filter(|model| !model.model.trim().is_empty());
        // What was chosen is kept as it is sent: that is what the thread then has.
        if let (Some(row), Some(sent)) = (row, &model)
            && let Some(chosen) = self.field.chosen.get_mut(&row.id)
            && let Some(model) = &mut chosen.model
        {
            model.clone_from(sent);
        }
        let model = model.as_ref().map(catalog::selection);
        let access = access.and_then(|(next, now)| (next != now).then_some(next));
        (model, access)
    }

    fn menu_target(&self) -> Option<String> {
        let id = self.menu_of().or_else(|| self.thread_id());
        id.map(str::to_owned)
    }

    pub(crate) fn change_model(&mut self, change: impl FnOnce(&mut ModelSelection)) {
        let Some(mut model) = self.menu_selection().map(Cow::into_owned) else {
            return;
        };
        change(&mut model);
        if let Some(thread) = self.menu_target() {
            self.pick_model(thread, model);
        }
        self.close_menu();
    }

    /// The model is chosen for a thread, which has it at once where it stays with its account.
    fn pick_model(&mut self, thread: String, model: ModelSelection) {
        let model = self.as_sent(model);
        // A thread that is not begun has nothing on the server to change.
        let row = self.view.shell.thread(&thread);
        let has = row.is_some_and(|row| catalog::same(&row.selection, &model));
        let stays = row.is_some_and(|row| row.selection.instance_id == model.instance_id);
        let chosen = self.field.chosen.entry(thread.clone()).or_default();
        if has && matches!(chosen.save, Save::Not) {
            chosen.model = None;
            return;
        }
        let selection = catalog::selection(&model);
        chosen.model = Some(model);
        chosen.save = Save::Not;
        if !stays {
            return;
        }
        let id = self.new_id("command");
        let command = commands::model(&id, &thread, selection);
        if let Some(chosen) = self.field.chosen.get_mut(&thread) {
            chosen.save = Save::UnderWay(id.clone());
        }
        self.call(Call::command(command), move |main, answer| {
            main.model_saved(&thread, &id, answer);
        });
    }

    /// The thread took the chosen model, or did not: then the choice stays for the next message.
    fn model_saved(&mut self, thread: &str, command: &str, answer: Result<Value, Refusal>) {
        let chosen = self.field.chosen.get_mut(thread);
        // What was chosen since waits for its own answer.
        let Some(chosen) = chosen
            .filter(|chosen| matches!(&chosen.save, Save::UnderWay(asked) if asked == command))
        else {
            return;
        };
        match answer {
            Ok(taken) => {
                chosen.save = Save::Since(taken["sequence"].as_i64().unwrap_or_default());
                self.field.settle(&self.view.shell);
            }
            Err(refusal) => {
                chosen.save = Save::Not;
                let why = commits::refusal_words(&refusal);
                self.notify(
                    Notice::error("Could not apply model selection")
                        .text(format!("This model pick was not saved. {why}")),
                );
            }
        }
    }

    /// Takes a model, of this thread's provider or of another: the server then hands the thread
    /// over with the next message.
    pub fn choose_model(&mut self, instance: &str, slug: &str) {
        if self.menu_of().is_none() {
            self.leave_several();
        }
        let own = self.menu_row().map(|row| &row.selection);
        let own = own.filter(|own| own.instance_id == instance && own.model == slug);
        let own = own.map(|own| own.options.clone());
        self.change_model(|model| {
            if model.instance_id != instance || model.model != slug {
                // Another model has other options; the thread's own has those it had.
                model.options = own.unwrap_or_default();
                model.instance_id = instance.to_owned();
                model.model = slug.to_owned();
            }
        });
    }

    /// The model is then chosen with every option as it stands, so that none of them changes with
    /// what the server takes for unsaid.
    pub fn choose_option(&mut self, id: &str, value: serde_json::Value) {
        let side = self.menu_of().map(str::to_owned);
        self.choose_option_of(side.as_deref(), id, value);
    }

    /// The same for the side chat `side`, or for the open thread, whatever list is open.
    pub(crate) fn choose_option_of(
        &mut self,
        side: Option<&str>,
        id: &str,
        value: serde_json::Value,
    ) {
        let Some(row) = self.field_row(side) else {
            return;
        };
        let thread = row.id.clone();
        let mut chosen = self.selection_of(row).into_owned();
        let model = self.catalog().shown(&chosen).model;
        let typed = model.and_then(|model| {
            let words = self.words_in(side);
            effort_button::typed(model, &words)
        });
        // The words would go on setting the level that is chosen here.
        match typed.filter(|(one, _)| one.id == id) {
            Some((_, Typed::Body)) => return,
            Some((_, Typed::Prefix(prefix))) => self.cut_before(side, prefix),
            None => {}
        }
        catalog::set(&mut chosen, id, value);
        if let Some(options) = many::complete(self.server_config().value(), &chosen) {
            chosen.options = options;
        }
        self.pick_model(thread, chosen);
        self.close_menu();
    }

    pub fn choose_access(&mut self, access: &'static str) {
        // A press on what already counts chooses nothing (`handleRuntimeModeChange`): it would go
        // along to a machine that has another. Before the settings are there it does.
        let same = self.menu_row().is_some_and(|row| {
            let chosen = self.field.chosen.get(&row.id).and_then(|one| one.access);
            chosen.unwrap_or(mode(row.access)) == access && self.knows_access(&row.id)
        });
        let target = self.menu_target();
        if let Some(thread) = &target {
            self.waiting_send_has_access(thread, access);
        }
        if let Some(thread) = target.filter(|_| !same) {
            self.field.chosen.entry(thread).or_default().access = Some(access);
        }
        self.close_menu();
    }

    /// Checks the branch out in the thread's folder, at once.
    pub fn choose_branch(&mut self, branch: &str) {
        let target = self.menu_row().map(|row| (row.id.clone(), row.cwd.clone()));
        if let Some((thread, cwd)) = target {
            let branch = branch.to_owned();
            self.act(Action::Switch {
                thread,
                cwd,
                branch,
            });
        }
        self.close_menu();
    }
}
