//! A new thread without a project, on whichever server (`useScratchProject.ts`): which one it
//! starts on, and what waits until that one has made its folder.

use rune::Tx;
use talia_native_client::connection::State as Connection;

use super::spread::{Choice, Goes};
use super::threads::Stage;
use super::{App, Main};
use crate::composer;

/// The folder that was asked of a server which is not the one on the window.
pub(super) struct Asked {
    server: String,
    /// The new thread to move there: its server, its id and the project it was in. None to begin
    /// one there.
    moved: Option<(String, String, String)>,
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
        let moved = (shown, draft.row.id.clone(), draft.row.project_id.clone());
        self.ask_scratch(server, Some(moved), tx);
    }

    fn ask_scratch(
        &mut self,
        server: String,
        moved: Option<(String, String, String)>,
        tx: &mut Tx,
    ) {
        let Some(there) = self.server_mut(&server) else {
            return;
        };
        there.make_scratch();
        self.scratch = Some(Asked { server, moved });
        self.scratch_tick(tx);
    }

    /// Goes on once the other server's list has the folder. Runs after anything was heard.
    pub(crate) fn scratch_tick(&mut self, tx: &mut Tx) -> bool {
        let Some(Asked { server, moved }) = self.scratch.take() else {
            return false;
        };
        let Some(there) = self.server_mut(&server) else {
            return false;
        };
        let Some(made) = there.scratch_made() else {
            // It is still asked; a refusal was said by its screen.
            if there.makes_scratch() {
                self.scratch = Some(Asked { server, moved });
            }
            return false;
        };
        let Some((from, id, project)) = moved else {
            self.open_there(&server, tx, |main| main.new_thread_in(&made));
            composer::focus_shown(self, tx);
            return true;
        };
        // Not if another thread or project was chosen since.
        let still = self.shown_server() == from
            && self.main().and_then(Main::new_draft).is_some_and(|draft| {
                draft.stage == Stage::Writing
                    && draft.row.id == id
                    && draft.row.project_id == project
            });
        if still {
            self.take_draft_to(&server, &made, Goes::Elsewhere, tx);
        }
        still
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
