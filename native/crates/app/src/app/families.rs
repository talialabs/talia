//! The subagents at rest that the list leaves out, read for what is on the screen
//! (`createThreadFamilyAtoms`): the client's list takes their rows.

use std::collections::HashMap;

use talia_native_client::connection::State as Connection;
use talia_native_client::shell::is_subagent_id;
use talia_native_client::threads::delete;
use talia_native_client::{Action, Call};

use super::Main;

#[derive(Default)]
pub(crate) struct State {
    /// On which connection and for which list each thread's family was asked for.
    asked: HashMap<String, (u64, u64)>,
}

impl Main {
    /// The server leaves them out of its list (`shellThreadFamilies`).
    fn families_offered(&self) -> bool {
        let config = self.server_config();
        config.value()["environment"]["capabilities"]["shellThreadFamilies"] == true
    }

    /// The thread is not in the list, and may be there all the same: only a read of its family
    /// that came back without it says that it is gone. Before the configuration is here, nothing
    /// says whether this server leaves any out (`initialConfig`, which the web app waits for).
    pub(crate) fn may_be_left_out(&self, thread: &str) -> bool {
        is_subagent_id(thread)
            && self.view.shell.thread(thread).is_none()
            && !self.view.shell.settled.contains(thread)
            && (self.view.shell.copied || !self.server_config().loaded() || self.families_offered())
    }

    /// Asks for the family of each open thread, and of a subagent shown beside one that the list
    /// does not have: once for each list the server sends, and again on a new connection.
    pub(super) fn read_families(&mut self) {
        let connected = matches!(self.view.connection, Connection::Connected { .. });
        let shell = &self.view.shell;
        if !connected || shell.copied || !shell.loaded || !self.families_offered() {
            return;
        }
        let list = shell.lists;
        let key = (self.handoff.connections, list);
        let mut wanted: Vec<String> = Vec::new();
        self.every_pane(|main| wanted.extend(main.thread_id().map(str::to_owned)));
        wanted.extend((self.shown_beside()).filter(|thread| self.may_be_left_out(thread)));
        for thread in wanted {
            if self.view.shell.settled.contains(&thread)
                || self.families.asked.get(&thread) == Some(&key)
            {
                continue;
            }
            self.families.asked.insert(thread.clone(), key);
            let call = Call::read("orchestration.getThreadFamily", delete::family_of(&thread));
            self.call(call, move |main, answer| {
                if let Ok(answer) = answer {
                    main.act(Action::HoldFamily {
                        thread,
                        list,
                        answer,
                    });
                }
            });
        }
    }
}
