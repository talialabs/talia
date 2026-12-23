//! The threads of every paired server in one list, as the web app has them
//! (`talia_native_client::shell::across`), and the way from a row to its server.

use std::collections::HashMap;
use std::sync::Arc;

use rune::Tx;
use talia_native_client::shell::ThreadRow;
use talia_native_client::shell::across::merged;
use talia_native_client::time::Millis;

use super::{App, Main, Screen};

/// A row of the sidebar's list.
#[derive(Clone)]
pub(crate) struct Listed {
    /// The environment of its server, for one that is not shown.
    pub there: Option<Arc<str>>,
    pub row: Arc<ThreadRow>,
    /// The thread's id; with its server where two servers have one of that id.
    pub key: String,
}

impl App {
    /// The list, with `main` the shown server's screen. Each server's rows are narrowed to the
    /// projects chosen on it.
    pub(crate) fn one_list(&self, main: &Main) -> Vec<Listed> {
        let current = self.machines.current.as_deref().unwrap_or_default();
        let lists = std::iter::once((current, main))
            .chain(self.machines.every_parked_by_id())
            .map(|(server, main)| (server, &main.view.shell.threads[..]));
        let placed = merged(lists, |server, row| {
            let screen = if server == current {
                Some(main)
            } else {
                self.machines.parked(server)
            };
            screen.is_some_and(|screen| screen.in_scope(&row.project_id))
        });
        let mut ids: HashMap<&str, usize> = HashMap::new();
        for it in &placed {
            *ids.entry(&it.row.id).or_default() += 1;
        }
        { placed.iter() }
            .map(|it| Listed {
                there: (it.server != current).then(|| Arc::from(it.server)),
                row: Arc::clone(it.row),
                key: if ids[it.row.id.as_str()] > 1 {
                    format!("{}:{}", it.server, it.row.id)
                } else {
                    it.row.id.clone()
                },
            })
            .collect()
    }

    /// Asks what the rows need and nobody has, of every server that is connected. Returns when to
    /// look again.
    pub(super) fn glance_tick(&mut self, now: Millis) -> Option<Millis> {
        let shown = match &mut self.screen {
            Screen::Main(main) => Some(&mut **main),
            Screen::Pairing(_) => None,
        };
        { shown.into_iter().chain(self.machines.every_parked()) }
            .filter_map(|main| main.glance_tick(now))
            .min()
    }

    /// The screen that knows about a row: the shown one, or that of the row's server.
    pub(crate) fn screen_of(&self, there: Option<&str>) -> Option<&Main> {
        match there {
            None => self.main(),
            Some(server) => self.machines.parked(server),
        }
    }

    /// A press on a row of a server that is not shown: that server is, with the thread.
    pub(crate) fn open_placed(&mut self, server: &str, thread: &str, in_tab: bool, tx: &mut Tx) {
        let Some(main) = self.main() else {
            return;
        };
        let shelves = (main.working_open, main.snoozed_open, main.settled_open);
        let Some(there) = self.machines.parked_main(server) else {
            return;
        };
        // The list stays as it is.
        (there.working_open, there.snoozed_open, there.settled_open) = shelves;
        // What was open there the last time is opened first, so that this goes over it.
        if there.view.shell.loaded {
            there.resume_tabs();
        }
        if in_tab {
            there.open_in_tab(thread);
        } else {
            there.open_row(thread);
        }
        self.switch_machine(server, tx);
    }
}
