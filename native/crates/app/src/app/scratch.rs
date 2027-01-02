//! A new thread without a project, on whichever server (`useScratchProject.ts`): which one it
//! starts on, and what waits until that one has made its folder.

use rune::Tx;
use talia_native_client::connection::State as Connection;

use super::spread::{Choice, Goes};
use super::threads::Stage;
use super::{App, Main, Notice};
use crate::composer;

/// The folder that was asked of a server which is not the one on the window.
pub(super) struct Asked {
    server: String,
    /// The new thread to move there. None to begin one there.
    moved: Option<Moved>,
}

struct Moved {
    /// The server it is on.
    from: String,
    id: String,
    /// The project it was in when that was asked for.
    project: String,
}

/// What became of the folder.
enum Folder {
    Asked,
    Made(String),
    /// Refused, which its screen said, or its server is not reached any more.
    Gone,
}

impl App {
    /// The server is reached and has a folder for threads without a project
    /// (`availableScratchWorkspaceRoot`).
    fn offers_scratch(&self, server: &str) -> bool {
        self.screen_of(server).is_some_and(reaches_scratch)
    }

    /// Where a thread without a project starts (`scratchEnvironmentId`): on this computer; where
    /// that has no folder for it, on the machine shown; else on the only one that has.
    pub(crate) fn scratch_server(&self) -> Option<&str> {
        let own = self.this_computer().into_iter();
        let mut first = own.chain([self.shown_server()]);
        if let Some(server) = first.find(|server| self.offers_scratch(server)) {
            return Some(server);
        }
        let main = self.main()?;
        let mut all = { self.every_screen(main) }.filter(|(_, screen)| reaches_scratch(screen));
        match (all.next(), all.next()) {
            (Some((only, _)), None) => Some(only),
            _ => None,
        }
    }

    /// A new thread without a project (`chat.newWithoutProject`).
    pub(crate) fn new_without_project(&mut self, tx: &mut Tx) {
        self.keep_typed_names();
        self.scratch.retain(|one| one.moved.is_some());
        self.stop_moving_draft();
        let server = self.scratch_server().map(str::to_owned);
        match server.filter(|server| server != self.shown_server()) {
            Some(server) => self.ask_scratch(server, None, tx),
            // It also says why there can be none.
            None => {
                if let Some(main) = self.main_mut() {
                    main.new_thread_without_project();
                    composer::focus(main, tx);
                }
            }
        }
    }

    /// It could start without a project but for the server on the window, which is away. The way to
    /// that keeps its place until it is back.
    pub(crate) fn scratch_is_away(&self) -> bool {
        self.scratch_server().is_none() && {
            let shown = self.main();
            shown.is_some_and(|main| !main.is_connected() && main.scratch_root().is_some())
        }
    }

    /// The new thread that is open goes on without a project.
    pub(crate) fn go_without_project(&mut self, tx: &mut Tx) {
        let Some(server) = self.scratch_server().map(str::to_owned) else {
            return;
        };
        self.go_without_project_on(server, tx);
    }

    /// The same on the machine that was chosen for it.
    pub(super) fn go_without_project_on(&mut self, server: String, tx: &mut Tx) {
        let shown = self.shown_server().to_owned();
        let Some(main) = self.main_mut() else {
            return;
        };
        if server == shown {
            main.start_without_project();
            return;
        }
        let Some(draft) = main.new_draft() else {
            return;
        };
        let moved = Moved {
            from: shown,
            id: draft.row.id.clone(),
            project: draft.row.project_id.clone(),
        };
        self.ask_scratch(server, Some(moved), tx);
    }

    /// Another machine or project was chosen for the open new thread, which ends what was asked for
    /// it before (`environmentChangeRef.current?.controller.abort()`).
    pub(super) fn stop_moving_draft(&mut self) {
        let shown = self.shown_server().to_owned();
        let Some(main) = self.main_mut() else {
            return;
        };
        let Some(id) = main.new_draft().map(|draft| draft.row.id.clone()) else {
            return;
        };
        main.forget_scratch_for(&id);
        self.scratch.retain(|one| {
            let moved = one.moved.as_ref();
            moved.is_none_or(|moved| moved.from != shown || moved.id != id)
        });
        self.tell_moving_drafts();
    }

    fn ask_scratch(&mut self, server: String, moved: Option<Moved>, tx: &mut Tx) {
        self.stop_moving_draft();
        let Some(there) = self.server_mut(&server) else {
            return;
        };
        there.make_scratch();
        self.scratch.push(Asked { server, moved });
        self.scratch_tick(tx);
    }

    /// Each new thread knows whether it is about to move: it is not sent meanwhile.
    fn tell_moving_drafts(&mut self) {
        let shown = self.shown_server().to_owned();
        let moving: Vec<(String, String)> = { self.scratch.iter() }
            .filter_map(|one| one.moved.as_ref())
            .map(|moved| (moved.from.clone(), moved.id.clone()))
            .collect();
        let of = |server: &str| {
            let there = moving.iter().filter(|(from, _)| from == server);
            there.map(|(_, id)| id.clone()).collect::<Vec<_>>()
        };
        for (server, main) in self.machines.parked_mut() {
            main.drafts_moving(&of(server));
        }
        let here = of(&shown);
        if let Some(main) = self.main_mut() {
            main.drafts_moving(&here);
        }
    }

    /// Goes on once the other server's list has the folder. Runs after anything was heard.
    pub(crate) fn scratch_tick(&mut self, tx: &mut Tx) -> bool {
        if self.scratch.is_empty() {
            return false;
        }
        // Once for each server: two new threads can wait for the same folder.
        let mut folders: Vec<(String, Folder)> = Vec::new();
        let mut over = Vec::new();
        for asked in std::mem::take(&mut self.scratch) {
            let server = &asked.server;
            if !folders.iter().any(|(known, _)| known == server) {
                let folder = { self.server_mut(server) }.map_or(Folder::Gone, folder_of);
                folders.push((server.clone(), folder));
            }
            let folder = folders.iter().find(|(known, _)| known == server);
            match folder.map(|(_, folder)| folder) {
                Some(Folder::Asked) if self.still_moves(&asked) => self.scratch.push(asked),
                Some(Folder::Made(made)) => over.push((asked, made.clone())),
                _ => {}
            }
        }
        let mut changed = false;
        for (asked, made) in over {
            changed |= self.scratch_is_there(&asked, &made, tx);
        }
        self.tell_moving_drafts();
        changed
    }

    /// The new thread is still open, in the project it was in, and was not sent.
    fn still_moves(&self, asked: &Asked) -> bool {
        let Some(moved) = &asked.moved else {
            return true;
        };
        self.screen_of(&moved.from).is_some_and(|main| {
            let pane = main.pane_of(&moved.id);
            let still = pane.and_then(|pane| {
                main.with_pane(pane, |main| {
                    main.new_draft().is_some_and(|draft| {
                        draft.stage == Stage::Writing && draft.row.project_id == moved.project
                    })
                })
            });
            still == Some(true)
        })
    }

    fn scratch_is_there(&mut self, asked: &Asked, made: &str, tx: &mut Tx) -> bool {
        let Some(moved) = &asked.moved else {
            self.open_there(&asked.server, tx, |main| main.new_thread_in(made));
            composer::focus_shown(self, tx);
            return true;
        };
        if !self.still_moves(asked) {
            return false;
        }
        let main = self.main();
        let in_front = self.shown_server() == moved.from
            && main.and_then(Main::thread_id) == Some(moved.id.as_str());
        if in_front {
            self.take_draft_to(&asked.server, made, Goes::Elsewhere, tx);
        } else if let Some(main) = self.main_mut() {
            // To move it would take the keyboard from the pane that has it by now.
            main.notify(
                Notice::info("The new thread stayed on its machine")
                    .text("You went on elsewhere while the other machine was being prepared."),
            );
        }
        true
    }

    /// The machines a thread without a project can run on: its own, and all others that have a
    /// folder for one (`useLogicalProjectEnvironments`). That project may not be there yet: then
    /// the choice names none.
    pub(super) fn machines_without_project(&self) -> Vec<Choice> {
        let Some(main) = self.main() else {
            return Vec::new();
        };
        let shown = self.shown_server();
        let mut machines: Vec<Choice> = { self.every_screen(main) }
            .filter(|(server, screen)| *server == shown || reaches_scratch(screen))
            .map(|(server, screen)| Choice {
                environment: server.to_owned(),
                project: screen.scratch_project().unwrap_or_default(),
                label: self.machine_name(server, screen),
                connected: matches!(screen.view.connection, Connection::Connected { .. }),
                current: server == shown,
            })
            .collect();
        machines.sort_by_cached_key(|one| (one.label.to_lowercase(), one.environment.clone()));
        machines
    }
}

fn reaches_scratch(main: &Main) -> bool {
    matches!(main.view.connection, Connection::Connected { .. }) && main.scratch_root().is_some()
}

fn folder_of(there: &mut Main) -> Folder {
    if !matches!(there.view.connection, Connection::Connected { .. }) {
        // Heard after a reconnect it would come out of nowhere.
        there.forget_scratch_for_window();
        return Folder::Gone;
    }
    match there.scratch_made() {
        Some(made) => Folder::Made(made),
        None if there.makes_scratch() => Folder::Asked,
        None => Folder::Gone,
    }
}
