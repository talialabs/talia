//! What the message field holds besides its text, per thread: pictures, what was chosen for the
//! next message, and the messages that wait.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use talia_native_client::catalog::{self, Catalog};
use talia_native_client::client::Action;
use talia_native_client::many;
use talia_native_client::send::Picture;
use talia_native_client::shell::{Access, ShellView, ThreadRow};
use talia_native_client::wire::ModelSelection;

use crate::app::{Main, attached_words};

/// The list that is open under the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Menu {
    Model,
    Options,
    Access,
    Branch,
}

/// Goes with the next message; the thread then has it.
#[derive(Clone, Default)]
pub(crate) struct Chosen {
    pub(crate) model: Option<ModelSelection>,
    pub(crate) access: Option<&'static str>,
}

#[derive(Default)]
pub struct Field {
    pub(crate) coming: crate::app::settings_chat::Coming,
    pub(crate) pictures: HashMap<String, Vec<Picture>>,
    /// Attachments that went with their chips, for an undo.
    pub(crate) gone: Vec<attached_words::Gone>,
    pub(crate) chosen: HashMap<String, Chosen>,
}

fn mode(access: Access) -> &'static str {
    match access {
        Access::Full => "full-access",
        Access::Auto => "auto",
        Access::Edits => "auto-accept-edits",
        Access::Supervised => "approval-required",
    }
}

impl Field {
    /// The model to send along, when another one than the thread's was chosen.
    fn changes(&mut self, row: Option<&ThreadRow>) -> Option<serde_json::Value> {
        let row = row?;
        let chosen = self.chosen.get(&row.id)?;
        let model = chosen
            .model
            .as_ref()
            .filter(|model| **model != row.selection);
        model.map(catalog::selection)
    }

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
                chosen.model = chosen.model.take().filter(|one| *one != row.selection);
            }
            chosen.access.is_some() || chosen.model.is_some()
        });
    }

    /// What is chosen for `from`'s next message goes for `to`'s too, a side chat of it.
    pub(crate) fn carry_choice(&mut self, from: &str, to: &str) {
        if let Some(chosen) = self.chosen.get(from).cloned() {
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
        let all = [
            Access::Full,
            Access::Auto,
            Access::Edits,
            Access::Supervised,
        ];
        let access = all.map(mode).into_iter().find(|one| Some(*one) == access);
        if model.is_some() || access.is_some() {
            self.chosen
                .insert(thread.to_owned(), Chosen { model, access });
        }
    }

    /// Drops what was chosen for a thread that has it by now.
    pub(crate) fn forget(&mut self, thread: &str) {
        self.chosen.remove(thread);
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

    /// Puts another picture where the one with these bytes is.
    pub fn replace_picture(&mut self, old: &Arc<[u8]>, picture: Picture) {
        // The thread's own message, or that of a side chat beside it.
        let is_old = |one: &Picture| Arc::ptr_eq(&one.bytes, old);
        let mut kept = self.field.pictures.iter();
        let Some(thread) = kept
            .find(|(_, kept)| kept.iter().any(is_old))
            .map(|(thread, _)| thread.clone())
        else {
            return;
        };
        self.make_thumbnail(&picture);
        let kept = self.field.pictures.entry(thread).or_default();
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
    pub fn queued(&mut self, run: &str, steer: bool) {
        let Some(thread) = self.thread() else {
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
        match self.menu_of() {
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
        let same = self.menu == Some(menu) && self.menu_of.as_deref() == side;
        self.menu = (!same).then_some(menu);
        self.menu_of = side.map(str::to_owned);
        self.line_focused = None;
        if self.menu == Some(Menu::Model) {
            self.start_model_list();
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
    pub fn selection(&self) -> Option<&ModelSelection> {
        self.thread_row().map(|row| self.selection_of(row))
    }

    /// The same for the thread the open list chooses for.
    #[must_use]
    pub(crate) fn menu_selection(&self) -> Option<&ModelSelection> {
        self.menu_row().map(|row| self.selection_of(row))
    }

    pub(crate) fn selection_of<'a>(&'a self, row: &'a ThreadRow) -> &'a ModelSelection {
        let chosen = self.field.chosen.get(&row.id);
        let model = chosen.and_then(|one| one.model.as_ref());
        model.unwrap_or(&row.selection)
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
        let model = chosen.and_then(|one| one.model.as_ref());
        let instance = &model.unwrap_or(&row.selection).instance_id;
        match self.catalog().provider(instance) {
            Some(provider) if !provider.modes.contains(&wanted) => {
                provider.modes.first().copied().unwrap_or(wanted)
            }
            _ => wanted,
        }
    }

    /// What goes along with a message: the model and the mode, where they differ from what the
    /// thread has.
    pub(crate) fn take_changes(
        &mut self,
        row: Option<&ThreadRow>,
    ) -> (Option<serde_json::Value>, Option<&'static str>) {
        let access = row.map(|row| (self.access_of(row), mode(row.access)));
        let model = self.field.changes(row);
        let access = access.and_then(|(next, now)| (next != now).then_some(next));
        (model, access)
    }

    fn menu_target(&self) -> Option<String> {
        let id = self.menu_of().or_else(|| self.thread_id());
        id.map(str::to_owned)
    }

    pub(crate) fn change_model(&mut self, change: impl FnOnce(&mut ModelSelection)) {
        let Some(mut model) = self.menu_selection().cloned() else {
            return;
        };
        change(&mut model);
        if let Some(thread) = self.menu_target() {
            self.field.chosen.entry(thread).or_default().model = Some(model);
        }
        self.close_menu();
    }

    /// Takes a model, of this thread's provider or of another: the server then hands the thread
    /// over with the next message.
    pub fn choose_model(&mut self, instance: &str, slug: &str) {
        if self.menu_of().is_none() {
            self.leave_several();
        }
        self.change_model(|model| {
            if model.instance_id != instance || model.model != slug {
                // Another model has other options.
                model.options.clear();
                model.instance_id = instance.to_owned();
                model.model = slug.to_owned();
            }
        });
    }

    pub fn choose_option(&mut self, id: &str, value: serde_json::Value) {
        self.change_model(|model| catalog::set(model, id, value));
    }

    pub fn choose_access(&mut self, access: &'static str) {
        if let Some(thread) = self.menu_target() {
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
