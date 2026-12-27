//! The name, the icon, the pin and the archiving of a project that several machines have: all are of
//! the project and not of one copy of it, so a change goes to every machine or, while one of them
//! cannot take it, to none (`useProjectGroupUpdate.ts`). Unlike there, one that refuses does not keep the change from the
//! others, and each that refused is named.

use std::sync::Arc;

use serde_json::Value;
use serde_json::json;
use talia_native_client::attached::{self, Source};
use talia_native_client::places::{files, projects};
use talia_native_client::project_setup::icon;
use talia_native_client::shell::groups::{groups, same_folder};
use talia_native_client::wire;
use talia_native_client::{Call, Refusal};

use super::notices::Notice;
use super::palette_rest::why;
use super::project_icons::Picked;
use super::{App, Main};

/// What is changed of a project wherever it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Title(String),
    Pinned(bool),
    /// Put away, which hides it and deletes nothing, or taken back: of the copies there are only
    /// those (server and project) that the page named when it was pressed.
    Archived {
        on: bool,
        told: Vec<(String, String)>,
    },
    /// A picture's path or what was chosen instead; neither is the automatic icon.
    Icon {
        picture: Option<String>,
        chosen: Option<Value>,
    },
    /// The picture that one of the copies has by a path outside the project's folder: for all.
    Spread {
        path: String,
        /// Which one it is, where another copy's is shown: a path may be of another file elsewhere.
        picked: Option<Picked>,
    },
    /// That picture itself, which each server keeps.
    Picture {
        name: String,
        bytes: Arc<[u8]>,
    },
}

/// Whether a picture's path is of a disk and not of the project's folder, which has the same files
/// on each machine.
pub(crate) fn is_outside(picture: &str) -> bool {
    let bytes = picture.as_bytes();
    let slash = |at: usize| matches!(bytes.get(at), Some(b'/' | b'\\'));
    let drive = bytes.first().is_some_and(u8::is_ascii_alphabetic) && bytes.get(1) == Some(&b':');
    slash(0) || (bytes.first() == Some(&b'~') && slash(1)) || (drive && slash(2))
}

/// The name of a picture that a server keeps itself: made of what is in it, so the same picture has
/// the same on every machine (`talia-projects`, `pictures.rs`).
fn kept_name(picture: &str) -> Option<&str> {
    let (folder, name) = picture.rsplit_once('/')?;
    let digest = name.split('.').next().unwrap_or_default();
    let hashed = digest.len() == 64 && digest.bytes().all(|one| one.is_ascii_hexdigit());
    (hashed && folder.ends_with("/project-icons")).then_some(name)
}

/// The SHA-256 of a picture that a server keeps itself.
pub(crate) fn kept_digest(picture: &str) -> Option<&str> {
    kept_name(picture)?.split('.').next()
}

/// Whether a server keeps the picture itself.
pub(crate) fn is_kept(picture: &str) -> bool {
    kept_name(picture).is_some()
}

/// Of the same picture the same, on each machine.
pub(crate) fn picture_name(picture: &str) -> &str {
    let inside = picture.strip_prefix("./").unwrap_or(picture);
    kept_name(picture).unwrap_or(inside)
}

impl Change {
    /// None where a picture goes first.
    fn call(&self, command: &str, project: &str) -> Option<Call> {
        Some(match self {
            Change::Title(title) => projects::rename(command, project, title),
            Change::Pinned(on) => projects::organize(command, project, "pinned", *on),
            Change::Archived { on, .. } => projects::organize(command, project, "archived", *on),
            Change::Icon { picture, chosen } => {
                icon::update(command, project, picture.as_deref(), chosen.as_ref())
            }
            Change::Spread { .. } | Change::Picture { .. } => return None,
        })
    }

    /// Whether it is for all that the lists show as one project, and not only for the same folder.
    fn organizes(&self) -> bool {
        matches!(self, Change::Pinned(_) | Change::Archived { .. })
    }

    /// The path of a picture that the other machines do not have there.
    fn outside(&self) -> Option<&str> {
        match self {
            Change::Icon { picture, .. } => picture.as_deref().filter(|one| is_outside(one)),
            Change::Spread { path, .. } => Some(path),
            _ => None,
        }
    }

    fn failed(&self) -> &'static str {
        match self {
            Change::Title(_) => "Failed to rename project",
            Change::Pinned(true) => "Failed to pin project",
            Change::Pinned(false) => "Failed to unpin project",
            Change::Archived { on: true, .. } => "Failed to archive project",
            Change::Archived { on: false, .. } => "Failed to unarchive project",
            Change::Icon { .. } | Change::Spread { .. } | Change::Picture { .. } => ICON_FAILED,
        }
    }
}

const ICON_FAILED: &str = "Failed to update project icon";

/// What a server's screen has of this.
#[derive(Default)]
pub(super) struct State {
    /// Changes of its projects that the servers are still to be told of.
    outbox: Vec<(String, Change)>,
    /// What this server did not take, and why.
    refused: Vec<(&'static str, String)>,
    /// Pins and archives, names, and icons that were sent and not answered.
    organizing: usize,
    naming: usize,
    giving: usize,
}

impl State {
    fn waiting(&mut self, change: &Change) -> &mut usize {
        match change {
            Change::Title(_) => &mut self.naming,
            Change::Pinned(_) | Change::Archived { .. } => &mut self.organizing,
            Change::Icon { .. } | Change::Spread { .. } | Change::Picture { .. } => {
                &mut self.giving
            }
        }
    }
}

/// A project on one machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Copied {
    pub(crate) server: String,
    pub(crate) project: String,
    pub(crate) machine: String,
    pub(crate) title: String,
    pub(crate) folder: String,
    pub(crate) pinned: bool,
    pub(crate) archived: bool,
    pub(crate) picture: Option<String>,
    /// Which picture that is, on whatever machine.
    pub(crate) picked: Option<Picked>,
    pub(crate) icon: Option<Value>,
    /// The machine is not connected.
    pub(crate) away: bool,
}

/// Whether these are on more than one machine.
fn are_several(copies: &[Copied]) -> bool {
    copies.iter().any(|one| one.server != copies[0].server)
}

impl App {
    /// The copies of a project that are called as it is and have its icon: on each machine that has one the same
    /// folder of the repository, itself first. Of several there
    /// the newest that was not put away.
    pub(crate) fn named_with(&self, main: &Main, project: &str) -> Vec<Copied> {
        let screens: Vec<_> = self.every_screen(main).collect();
        self.copies(&screens, self.shown_server(), project, true)
    }

    /// The copies of a project that are pinned and archived with it: all that the lists show as one project.
    pub(crate) fn pinned_with(&self, main: &Main, project: &str) -> Vec<Copied> {
        let screens: Vec<_> = self.every_screen(main).collect();
        self.copies(&screens, self.shown_server(), project, false)
    }

    /// The copies of a project that its settings are for: those it shares its name with.
    pub(super) fn copies_of(&self, server: &str, project: &str) -> Vec<Copied> {
        let screens: Vec<_> = self.all_screens().collect();
        self.copies(&screens, server, project, true)
    }

    fn copies(
        &self,
        screens: &[(&str, &Main)],
        server: &str,
        project: &str,
        named: bool,
    ) -> Vec<Copied> {
        let Some((_, own)) = screens.iter().find(|(id, _)| *id == server) else {
            return Vec::new();
        };
        let lists = { screens.iter() }.map(|(id, main)| (*id, &main.view.shell.projects[..]));
        let found = groups(lists, server, &own.grouping_rules());
        let is_it = |id: &str, one: &str| id == server && one == project;
        let group = found.iter().find(|group| {
            let mut members = group.members.iter();
            members.any(|one| is_it(one.server, &one.project.id))
        });
        let Some(group) = group else {
            return Vec::new();
        };
        let mut members = group.members.clone();
        members.sort_by_key(|one| !is_it(one.server, &one.project.id));
        if named && let Some(first) = members.first().copied() {
            members.retain(|one| same_folder(first.project, one.project));
            let mut chosen = vec![first];
            for one in &members {
                let Some(held) = chosen.iter_mut().find(|held| held.server == one.server) else {
                    chosen.push(*one);
                    continue;
                };
                let (now, next) = (held.project, one.project);
                let newer = (!next.archived, &next.updated_at) > (!now.archived, &now.updated_at);
                if held.server != server && newer {
                    *held = *one;
                }
            }
            members = chosen;
        }
        { members.into_iter() }
            .filter_map(|one| {
                let (_, screen) = screens.iter().find(|(id, _)| *id == one.server)?;
                Some(self.copied(one.server, screen, one.project))
            })
            .collect()
    }

    fn copied(&self, server: &str, screen: &Main, project: &wire::Project) -> Copied {
        Copied {
            server: server.to_owned(),
            project: project.id.clone(),
            machine: self.machine_name(server, screen),
            title: project.title.clone(),
            folder: project.workspace_root.clone(),
            pinned: project.pinned,
            archived: project.archived,
            picture: project.favicon_path.clone(),
            picked: screen.picked_picture(server, project),
            icon: project.project_icon.clone(),
            away: self.is_away(server),
        }
    }

    /// Pins these projects, which the list shows as one, or unpins them.
    pub(crate) fn pin_projects(&mut self, members: &[(Arc<str>, String)], pinned: bool) {
        let copies: Vec<Copied> = { members.iter() }
            .filter_map(|(server, project)| {
                let screen = self.server_screen(server)?;
                Some(self.copied(server, screen, &screen.project(project)?))
            })
            .collect();
        self.change_copies(&copies, &Change::Pinned(pinned), are_several(&copies));
    }

    /// Sends the names, icons, pins and archives that were changed to every machine that has the project, and says
    /// which did not take one. For every `poll`, and before the app ends.
    pub(super) fn tend_project_copies(&mut self) -> bool {
        let mut changed = false;
        for server in self.all_servers() {
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            for (project, change) in std::mem::take(&mut main.project_setup.copies.outbox) {
                changed = true;
                let screens: Vec<_> = self.all_screens().collect();
                let mut copies = self.copies(&screens, &server, &project, !change.organizes());
                if let Change::Archived { told, .. } = &change {
                    copies.retain(|one| {
                        let mut told = told.iter();
                        told.any(|(server, id)| *server == one.server && *id == one.project)
                    });
                }
                drop(screens);
                // It has just gone: its server says so.
                if copies.is_empty() {
                    if let Some(main) = self.server_mut(&server) {
                        main.change_copy(&project, change, false);
                    }
                    continue;
                }
                // For one machine alone the path is enough.
                let alone = matches!(change, Change::Icon { .. }) && copies.len() == 1;
                if let Some(path) = change.outside().filter(|_| !alone) {
                    self.get_picture(&copies, &change, path);
                    continue;
                }
                let several = are_several(&copies);
                if let Change::Picture { name, .. } = &change {
                    let has =
                        |one: &Copied| one.picture.as_deref().and_then(kept_name) == Some(name);
                    copies.retain(|one| one.icon.is_some() || !has(one));
                }
                let went = self.change_copies(&copies, &change, several);
                if let (false, Change::Title(title)) = (went, &change)
                    && let Some(main) = self.server_mut(&server)
                {
                    main.rename_refused(&project, title);
                }
            }
        }
        let mut said = Vec::new();
        for server in self.all_servers() {
            let Some(main) = self.server_mut(&server) else {
                continue;
            };
            let mut refused = std::mem::take(&mut main.project_setup.copies.refused);
            refused.dedup();
            if refused.is_empty() {
                continue;
            }
            let Some(main) = self.server_screen(&server) else {
                continue;
            };
            let machine = self.machine_name(&server, main);
            said.extend(
                { refused.into_iter() }.map(|(what, why)| (format!("{what} on {machine}"), why)),
            );
        }
        for (title, why) in said {
            changed = true;
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error(title).text(why));
            }
        }
        changed
    }

    /// Has the machine whose picture it is read it, for all of these. Nothing is changed while one
    /// of them cannot take it, which is said.
    fn get_picture(&mut self, copies: &[Copied], change: &Change, path: &str) {
        if let Some(why) = self.cannot_change(copies, change) {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error(change.failed()).text(why));
            }
            return;
        }
        // One that is chosen now is of the machine it is chosen on, which is the first.
        let chosen = matches!(change, Change::Icon { .. });
        let from = match change {
            Change::Spread {
                picked: Some(picked),
                ..
            } => {
                let same = |one: &&Copied| one.picked.as_ref() == Some(picked);
                let mut all = copies.iter().filter(same);
                // The one whose picture is shown has the file; another may have lost it.
                let shown = all.clone().find(|one| one.picture.as_deref() == Some(path));
                shown.or_else(|| all.next())
            }
            _ => { copies.iter() }.find(|one| chosen || one.picture.as_deref() == Some(path)),
        };
        if let Some(from) = from
            && let Some(main) = self.server_mut(&from.server)
        {
            // The same picture has another path on another machine.
            let path = from.picture.as_deref().filter(|_| !chosen).unwrap_or(path);
            main.get_own_picture(&from.project, path, chosen);
        }
    }

    /// Whether the change was sent. It is not while one of the machines cannot take it, which is
    /// said. With `several` machines each is named, also when only one is left to be told.
    fn change_copies(&mut self, copies: &[Copied], change: &Change, several: bool) -> bool {
        if several && let Some(why) = self.cannot_change(copies, change) {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::error(change.failed()).text(why));
            }
            return false;
        }
        for one in copies {
            if let Some(main) = self.server_mut(&one.server) {
                main.change_copy(&one.project, change.clone(), several);
            }
        }
        true
    }

    /// Why these copies cannot all be changed now.
    fn cannot_change(&self, copies: &[Copied], change: &Change) -> Option<String> {
        copies.iter().find_map(|one| {
            let name = &one.machine;
            let screen = self.server_screen(&one.server)?;
            if one.away {
                Some(format!("Connect {name} and try again."))
            } else if change.organizes() && !screen.organizes_projects() {
                let what = match change {
                    Change::Archived { .. } => "cannot archive projects",
                    _ => "does not keep pins",
                };
                Some(format!("{name} {what}. Update it and try again."))
            } else if (change.outside().is_some() || matches!(change, Change::Picture { .. }))
                && !screen.keeps_project_pictures()
            {
                let what = "cannot keep a picture from outside the project";
                Some(format!("{name} {what}. Update it and try again."))
            } else {
                None
            }
        })
    }
}

impl Main {
    /// Has the project called `title` on every machine that has it.
    pub(super) fn rename_project_to(&mut self, project: &str, title: &str) {
        let change = Change::Title(title.to_owned());
        let outbox = &mut self.project_setup.copies.outbox;
        outbox.push((project.to_owned(), change));
    }

    /// "Pin project" and "Unpin project", on every machine that has it.
    pub fn pin_project(&mut self, project: &str, pinned: bool) {
        let change = Change::Pinned(pinned);
        let outbox = &mut self.project_setup.copies.outbox;
        outbox.push((project.to_owned(), change));
    }

    /// Puts the project away, or takes that back, with the copies of it that were `told`, each by
    /// its server and id; none is itself alone. One that came since was not read by anybody and is left as it is.
    pub fn archive_project(&mut self, project: &str, on: bool, told: Vec<(String, String)>) {
        let outbox = &mut self.project_setup.copies.outbox;
        outbox.push((project.to_owned(), Change::Archived { on, told }));
    }

    /// Adding an archived project's folder again brings the project back, on this machine, at once:
    /// a thread is made in it next.
    pub(super) fn bring_project_back(&mut self, project: &str) {
        let mut projects = self.view.shell.projects.iter();
        if projects.any(|one| one.id == project && one.archived) {
            let (on, told) = (false, Vec::new());
            self.change_copy(project, Change::Archived { on, told }, false);
        }
    }

    /// Gives the project this icon on every machine that has it.
    pub(super) fn give_icon_to(
        &mut self,
        project: &str,
        picture: Option<String>,
        chosen: Option<Value>,
    ) {
        let outbox = &mut self.project_setup.copies.outbox;
        outbox.push((project.to_owned(), Change::Icon { picture, chosen }));
    }

    /// Gives the picture at this path, which one of the machines has, to every one.
    pub(super) fn spread_picture(&mut self, project: &str, path: String, picked: Option<Picked>) {
        let outbox = &mut self.project_setup.copies.outbox;
        outbox.push((project.to_owned(), Change::Spread { path, picked }));
    }

    /// Reads a picture from outside the project's folder off this server, through the project's
    /// icon: `chosen` has it set as that first. Then it goes to every machine.
    fn get_own_picture(&mut self, project: &str, path: &str, chosen: bool) {
        self.project_setup.copies.giving += 1;
        let (project, path) = (project.to_owned(), path.to_owned());
        if !chosen {
            self.read_own_picture(project, path);
            return;
        }
        self.forget_project_picture(&project, Some(&path));
        let call = icon::update(&self.new_id("command"), &project, Some(&path), None);
        self.call(call, move |main, answer| match answer {
            Ok(_) => main.read_own_picture(project, path),
            Err(refusal) => main.picture_failed(why(&refusal)),
        });
    }

    fn read_own_picture(&mut self, project: String, path: String) {
        const GONE: &str = "The picture is not there any more. Choose it again.";
        let Some(folder) = self.project(&project).map(|one| one.workspace_root.clone()) else {
            self.project_setup.copies.giving -= 1;
            return;
        };
        let resource = json!({"_tag": "project-favicon", "cwd": folder, "path": path});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let answer = match answer {
                Ok(answer) => answer,
                Err(refusal) => return main.picture_failed(why(&refusal)),
            };
            // Without that file the server names the one it finds instead.
            let address = attached::address(&answer).filter(|_| answer["sourcePath"] == *path);
            let Some(address) = address else {
                return main.picture_failed(GONE.to_owned());
            };
            let name = path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_owned();
            let read = move |main: &mut Self, file: Result<attached::File, Refusal>| match file {
                Ok(file) => {
                    let copies = &mut main.project_setup.copies;
                    copies.giving -= 1;
                    let bytes = file.bytes;
                    let change = Change::Picture { name, bytes };
                    copies.outbox.push((project, change));
                }
                Err(refusal) => main.picture_failed(why(&refusal)),
            };
            main.get_file(Source::Path(address.to_owned()), |_| None, read);
        });
    }

    /// The app says it, with the machine's name.
    fn picture_failed(&mut self, why: String) {
        let copies = &mut self.project_setup.copies;
        copies.giving -= 1;
        copies.refused.push((ICON_FAILED, why));
    }

    /// A pin or an archive was sent and not answered.
    #[must_use]
    pub fn organizing_project(&self) -> bool {
        self.project_setup.copies.organizing > 0
    }

    /// A name was sent and not answered.
    pub(crate) fn naming_project(&self) -> bool {
        self.project_setup.copies.naming > 0
    }

    /// An icon is on its way and not answered.
    #[must_use]
    pub fn giving_icon(&self) -> bool {
        let copies = &self.project_setup.copies;
        let mut queued = copies.outbox.iter();
        let is_icon = |one: &Change| one.failed() == ICON_FAILED;
        copies.giving > 0 || queued.any(|(_, one)| is_icon(one))
    }

    fn change_copy(&mut self, project: &str, change: Change, several: bool) {
        if let Change::Icon { picture, .. } = &change {
            self.forget_project_picture(project, picture.as_deref());
        }
        let project = project.to_owned();
        if let Some(call) = change.call(&self.new_id("command"), &project) {
            *self.project_setup.copies.waiting(&change) += 1;
            self.call(call, move |main, answer| {
                main.copy_changed(&project, &change, several, answer);
            });
        } else if let Change::Picture { name, bytes } = &change {
            *self.project_setup.copies.waiting(&change) += 1;
            let file = files::File::new(0, name, bytes.to_vec());
            self.send_picture(project, file, move |main, project, answer| {
                main.copy_changed(project, &change, several, answer);
            });
        }
    }

    /// Uploads a picture and has the project take it.
    fn send_picture(
        &mut self,
        project: String,
        file: files::File,
        then: impl FnOnce(&mut Self, &str, Result<Value, Refusal>) + 'static,
    ) {
        self.call(file.ask(), move |main, answer| {
            let place = match answer {
                Ok(place) => place,
                refused => return then(main, &project, refused),
            };
            let Some((upload, path)) = files::address(&place) else {
                let refusal = Refusal {
                    tag: String::new(),
                    text: "Upload failed.".to_owned(),
                };
                return then(main, &project, Err(refusal));
            };
            let upload = upload.to_owned();
            main.upload(
                path.to_owned(),
                file.mime,
                file.bytes,
                move |main, answer| {
                    if answer.is_err() {
                        return then(main, &project, answer);
                    }
                    let command = main.new_id("command");
                    let call = icon::update_with_upload(&command, &project, &upload);
                    main.call(call, move |main, answer| then(main, &project, answer));
                },
            );
        });
    }

    fn copy_changed(
        &mut self,
        project: &str,
        change: &Change,
        several: bool,
        answer: Result<Value, Refusal>,
    ) {
        *self.project_setup.copies.waiting(change) -= 1;
        let Err(refusal) = answer else { return };
        if let Change::Title(title) = change {
            self.rename_refused(project, title);
        }
        // Where several have it the machine is named, by the app, which knows them.
        if several {
            let refused = &mut self.project_setup.copies.refused;
            refused.push((change.failed(), why(&refusal)));
        } else {
            self.notify(Notice::error(change.failed()).text(why(&refusal)));
        }
    }
}
