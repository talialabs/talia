//! The runs about the issue or pull request on the screen, asked of every server that has
//! workflows when its page opens (`workflowRunsAboutEverywhere`).

use std::collections::HashMap;

use rune::Tx;
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::workflows::about;
use talia_native_client::workflows::list::Node;

use crate::app::pages::Page;
use crate::app::{App, Main};

/// What one server said, by what it was asked.
#[derive(Default)]
pub struct State {
    said: HashMap<String, Vec<Node>>,
}

impl App {
    /// The page of an item has opened, or another server can say something of it.
    pub fn ask_runs_about(&mut self, item: &Value) {
        let Some(main) = self.main() else { return };
        let servers: Vec<String> = (self.workflow_servers(main).into_iter())
            .map(|(server, _)| server.to_owned())
            .collect();
        for server in servers {
            if let Some(main) = self.server_mut(&server) {
                main.read_runs_about(item);
            }
        }
    }

    /// Shows a run of `server` on the workflows page; that server comes to the front.
    pub fn open_run_of(&mut self, server: &str, run_id: &str, tx: &mut Tx) {
        if server != self.shown_server()
            && let Some(main) = self.main_mut()
        {
            // The page that is left no longer follows its server's list.
            main.drop_page(Page::Workflows);
        }
        let run = run_id.to_owned();
        self.open_there(server, tx, move |main| {
            main.close_workflow_beside();
            main.open_page(Page::Workflows);
            main.in_page(Page::Workflows, |main| main.open_workflow_run(&run));
        });
    }
}

impl Main {
    /// The runs this server has about what `asked` names, once it has said.
    #[must_use]
    pub fn runs_about(&self, asked: &str) -> &[Node] {
        self.workflows
            .about
            .said
            .get(asked)
            .map_or(&[], Vec::as_slice)
    }

    /// What was said before stays until the new answer, also if none comes.
    fn read_runs_about(&mut self, item: &Value) {
        let item = item.clone();
        self.call(
            Call::read(about::ABOUT, item.clone()),
            move |main, answer| {
                if let Ok(value) = answer {
                    main.set_runs_about(&item, &value);
                }
            },
        );
    }

    /// An answer of `workflows.about`. Scenes give their own.
    pub fn set_runs_about(&mut self, item: &Value, answer: &Value) {
        let asked = talia_json::stringify(item);
        self.workflows.about.said.insert(asked, about::rows(answer));
    }
}
