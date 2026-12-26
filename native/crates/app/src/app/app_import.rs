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

    /// The box "Also copy API keys", where the server can do that.
    #[must_use]
    pub fn import_copies_keys(&self) -> Option<bool> {
        app_import::offers_keys(self.server_config().value()).then_some(self.first_run.copies_keys)
    }

    /// A press on it.
    pub fn toggle_import_keys(&mut self) {
        self.first_run.copies_keys = !self.first_run.copies_keys;
    }

    /// Whether the server found T3 Code on its computer and can import it.
    #[must_use]
    pub fn other_app_is_there(&self) -> bool {
        app_import::offered(self.server_config().value())
    }

    /// In the new thread of `project`: chooses an agent that can, and sends the words. Where the
    /// person ticked the API keys, the server hears first that this thread's import may bring them:
    /// a tick for a thread that never starts is nothing to another.
    pub(super) fn send_app_import(&mut self, project: &str) {
        if self.first_run.tells_keys {
            return;
        }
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
        self.begin_app_import(thread);
    }

    /// Tells the server what the box says, where it has heard something else of this thread, and
    /// then sends the words. A new thread that could not start is taken again by the next press, and
    /// the box may be another by then.
    fn begin_app_import(&mut self, thread: String) {
        let copies = self.import_copies_keys() == Some(true);
        let heard = match &self.first_run.keys_told {
            Some((told, heard)) if *told == thread => *heard,
            _ => Some(false),
        };
        if heard == Some(copies) {
            self.say_app_import(&thread);
            return;
        }
        self.first_run.tells_keys = true;
        self.first_run.keys_told = Some((thread.clone(), None));
        let call = app_import::allow_keys(&thread, copies);
        self.call(call, move |main, answer| {
            main.first_run.tells_keys = false;
            match answer {
                Ok(_) => {
                    main.first_run.keys_told = Some((thread.clone(), Some(copies)));
                    // The box may have changed meanwhile.
                    main.begin_app_import(thread);
                }
                Err(refusal) => {
                    main.notify(Notice::error(NOT_STARTED).text(refusal.text));
                }
            }
        });
    }

    fn say_app_import(&mut self, thread: &str) {
        // Both could have changed while the server was told.
        let is_open = { self.new_draft() }.is_some_and(|draft| draft.row.id == thread);
        if !is_open || !self.field_is_free() {
            self.notify(Notice::error(NOT_STARTED));
            return;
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
        // The next tick sends it. The box was for this one.
        self.hold(thread, false, None);
        self.first_run.copies_keys = false;
    }
}
