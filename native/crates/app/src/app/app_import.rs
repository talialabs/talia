//! "Import from T3 Code": a new thread in which an agent brings everything with the server's tool
//! (`talia_native_client::first_run::app_import`).

use talia_native_client::first_run::app_import;
use talia_native_client::threads::Mode;

use super::notices::Notice;
use super::{App, Main};

pub(super) const NOT_STARTED: &str = "Could not start the import";

impl App {
    /// The press of "Import from T3 Code", in the settings or in the welcome, which it ends.
    pub fn import_other_app(&mut self) {
        let Some(main) = self.main() else {
            return;
        };
        let instance = main.selection().map(|now| now.instance_id.clone());
        let instance = instance.unwrap_or_default();
        let can = if main.welcome_imports() {
            // It would end the welcome, and with it what is on its way there.
            Err("Projects and threads are being imported. Try again when they are here.")
        } else {
            app_import::agent(main.server_config().value(), &instance).map(|_| ())
        };
        if let Err(why) = can {
            if let Some(main) = self.main_mut() {
                main.notify(Notice::info(NOT_STARTED).text(why));
            }
            return;
        }
        self.end_welcome();
        // Also one that no welcome shows now: what was chosen there has begun.
        self.forget_page();
        if let Some(main) = self.main_mut() {
            main.import_other_app();
        }
    }
}

impl Main {
    /// Whether projects and their threads are on their way.
    pub(crate) fn welcome_imports(&self) -> bool {
        { self.first_run.welcome.as_ref() }.is_some_and(|one| one.importing)
    }

    /// Whether the server found T3 Code on its computer and can import it.
    #[must_use]
    pub fn other_app_is_there(&self) -> bool {
        app_import::offered(self.server_config().value())
    }

    /// In the new thread of `project`: chooses an agent that can, and sends the words.
    pub(super) fn send_app_import(&mut self, project: &str) {
        self.new_thread_in(project);
        let new = self.new_draft();
        let Some(thread) = new
            .filter(|draft| draft.row.project_id == project)
            .map(|draft| draft.row.id.clone())
        else {
            self.notify(Notice::error(NOT_STARTED));
            return;
        };
        let instance = self.selection().map(|now| now.instance_id.clone());
        let instance = instance.unwrap_or_default();
        match app_import::agent(self.server_config().value(), &instance) {
            Ok(None) => {}
            Ok(Some(other)) => self.choose_model(&other.instance, &other.model),
            Err(why) => {
                self.notify(Notice::info(NOT_STARTED).text(why));
                return;
            }
        }
        // One agent, on the computer that has the other app, in the project's own folder and on the
        // branch that is there: an empty new thread may be for several models or for another machine,
        // and a new worktree would wait for a branch.
        self.leave_several();
        self.choose_mode(Mode::Checkout);
        if let Some(draft) = self.open_draft_mut() {
            draft.base = None;
            draft.route.manual = true;
        }
        self.set_draft_words(app_import::PROMPT);
        // The next tick sends it.
        self.hold(&thread, false, None);
    }
}
