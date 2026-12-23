//! Groups of threads on the screen: what the row's menu does with them, and the window that adds a
//! thread to a group, renames one or takes its threads out (`ThreadGroupDialog.tsx`). A group is
//! of no one server, so the window is the app's and each change goes to its thread's server.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use rune::TextEdit;
use talia_native_client::Call;
use talia_native_client::commits::refusal_words;
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread_groups::{self, Group};

use super::{App, Main};
use crate::app::notices::Notice;

const FAILED: &str = "Some threads could not be updated";

/// What the window is about.
pub enum Asks {
    /// This thread into a group, a new one or one there is.
    Add {
        server: Arc<str>,
        thread: String,
        /// The group it was in when the user asked.
        was: Option<Group>,
    },
    Rename(Group),
    Dissolve(Group),
}

#[derive(Default)]
struct Sent {
    waiting: usize,
    failed: usize,
    /// Every change was answered and none refused: the window is over.
    over: bool,
    /// A refusal was said, for all that were sent together.
    told: bool,
}

pub struct Dialog {
    pub asks: Asks,
    pub name: TextEdit,
    /// Another for each window, so that each takes the keyboard anew.
    pub number: u64,
    sent: Rc<RefCell<Sent>>,
}

impl Dialog {
    /// A change is on its way: nothing in the window can be pressed.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.sent.borrow().waiting > 0
    }
}

#[derive(Default)]
pub struct Groups {
    dialog: Option<Dialog>,
    asked: u64,
}

/// One thread, and the group it was in.
struct Change {
    server: Arc<str>,
    thread: String,
    was: Option<Group>,
}

impl App {
    /// The open window.
    #[must_use]
    pub fn group_dialog(&self) -> Option<&Dialog> {
        self.groups
            .dialog
            .as_ref()
            .filter(|dialog| !dialog.sent.borrow().over)
    }

    /// What the window's field writes into.
    pub(crate) fn group_name(&mut self) -> &mut TextEdit {
        match &mut self.groups.dialog {
            Some(dialog) => &mut dialog.name,
            None => &mut self.nowhere,
        }
    }

    pub fn ask_group(&mut self, asks: Asks) {
        let name = match &asks {
            Asks::Add { .. } | Asks::Dissolve(_) => "",
            Asks::Rename(group) => &group.name,
        };
        self.groups.asked += 1;
        self.groups.dialog = Some(Dialog {
            name: TextEdit::new(name),
            number: self.groups.asked,
            sent: Rc::default(),
            asks,
        });
    }

    pub fn close_group_dialog(&mut self) {
        if self.group_dialog().is_some_and(|dialog| !dialog.busy()) {
            self.groups.dialog = None;
        }
    }

    /// The threads of the servers that have groups on, each with its server.
    fn grouping_rows<'a>(
        &'a self,
        main: &'a Main,
    ) -> impl Iterator<Item = (&'a str, &'a ThreadRow)> {
        self.every_screen(main)
            .filter(|(_, screen)| thread_groups::enabled(screen.server_config().value()))
            .flat_map(|(server, screen)| {
                let rows = screen.view.shell.threads.iter();
                rows.map(move |row| (server, &**row))
            })
    }

    /// The groups the window offers for its thread, narrowed by what is typed, and the one the
    /// typed name is (`namedGroup`).
    #[must_use]
    pub fn offered_groups(&self, main: &Main) -> (Vec<Group>, Option<Group>) {
        let Some(dialog) = self.group_dialog() else {
            return Default::default();
        };
        let Asks::Add { was, .. } = &dialog.asks else {
            return Default::default();
        };
        let listed = thread_groups::listed(self.grouping_rows(main).map(|(_, row)| row));
        let typed = thread_groups::name(&dialog.name.text).map(|name| name.to_lowercase());
        let named = { listed.iter() }
            .find(|group| typed == Some(group.name.to_lowercase()))
            .cloned();
        let has = was.as_ref().map(|group| group.id.as_str());
        let mut offered = thread_groups::joinable(listed, &[has]);
        if let Some(typed) = typed {
            offered.retain(|group| group.name.to_lowercase().contains(&typed));
        }
        (offered, named)
    }

    /// The window's button: into the named group, or with a new name, and out of it for all.
    pub fn submit_group(&mut self) {
        let Some(main) = self.main() else {
            return;
        };
        let (_, named) = self.offered_groups(main);
        let Some(dialog) = self.group_dialog() else {
            return;
        };
        let typed = thread_groups::name(&dialog.name.text);
        // The server an id is to be made for, where the group is a new one.
        let mut new_on = None;
        let group = match (&dialog.asks, typed) {
            (Asks::Dissolve(_), _) => None,
            (_, None) => return,
            (Asks::Rename(group), Some(name)) => Some(Group {
                name,
                ..group.clone()
            }),
            (Asks::Add { server, .. }, Some(name)) => {
                if named.is_none() {
                    new_on = Some(Arc::clone(server));
                }
                named.or(Some(Group {
                    name,
                    ..Group::default()
                }))
            }
        };
        let group = match (group, new_on) {
            (Some(mut group), Some(server)) => {
                let Some(main) = self.server_mut(&server) else {
                    return;
                };
                group.id = main.new_id("group").replace(':', "-");
                Some(group)
            }
            (group, _) => group,
        };
        self.apply_group(group);
    }

    /// Sends the window's change to every thread it is about.
    pub fn apply_group(&mut self, group: Option<Group>) {
        let Some(dialog) = self.group_dialog().filter(|dialog| !dialog.busy()) else {
            return;
        };
        let sent = Rc::clone(&dialog.sent);
        let changes = match &dialog.asks {
            Asks::Add {
                server,
                thread,
                was,
            } => vec![Change {
                server: Arc::clone(server),
                thread: thread.clone(),
                was: was.clone(),
            }],
            // Every member, also those the list does not show now.
            Asks::Rename(of) | Asks::Dissolve(of) => match self.main() {
                Some(main) => { self.grouping_rows(main) }
                    .filter_map(|(server, row)| {
                        let has = &row.group.as_deref()?.group;
                        (has.id == of.id).then(|| Change {
                            server: Arc::from(server),
                            thread: row.id.clone(),
                            was: Some(has.clone()),
                        })
                    })
                    .collect(),
                None => return,
            },
        };
        *sent.borrow_mut() = Sent {
            over: changes.is_empty(),
            ..Sent::default()
        };
        for change in changes {
            self.send_group(change, group.as_ref(), &sent);
        }
    }

    /// Takes one thread out of its group, or puts it into one, without a window.
    pub fn set_group(&mut self, server: &str, thread: &str, group: Option<&Group>) {
        let row = self
            .server_screen(server)
            .and_then(|main| main.listed(thread));
        let Some(row) = row else {
            return;
        };
        let change = Change {
            server: Arc::from(server),
            thread: thread.to_owned(),
            was: row.group.as_deref().map(|member| member.group.clone()),
        };
        self.send_group(change, group, &Rc::default());
    }

    fn send_group(&mut self, change: Change, group: Option<&Group>, sent: &Rc<RefCell<Sent>>) {
        let Some(main) = self.server_mut(&change.server) else {
            return;
        };
        let command = main.new_id("command");
        let payload = thread_groups::set(&command, &change.thread, group, change.was.as_ref());
        sent.borrow_mut().waiting += 1;
        let sent = Rc::clone(sent);
        main.call(Call::command(payload), move |main, answer| {
            let mut sent = sent.borrow_mut();
            sent.waiting -= 1;
            if let Err(refusal) = answer {
                sent.failed += 1;
                if !std::mem::replace(&mut sent.told, true) {
                    main.notify(Notice::error(FAILED).text(refusal_words(&refusal)));
                }
            }
            sent.over = sent.waiting == 0 && sent.failed == 0;
        });
    }
}
