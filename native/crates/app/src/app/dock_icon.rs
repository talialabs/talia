//! Says once that the Dock still has talia's icon from before the letter t, to who has that
//! ([`talia_native_client::dock_icon`]), and has the Dock take the new one when the person asks for it.
//! The message is of no server: when the screen it stands on goes, the next one has it.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};

use serde_json::json;
use talia_native_client::dock_icon::{Dock, Seen};
use talia_native_client::time::Millis;

use super::notices::Notice;
use super::{App, Main};

/// Kept once there is nothing to say any more: put away or repaired.
const SETTLED: &str = "dockIconSettled";

pub const TITLE: &str = "Your Dock still shows talia's old icon";
const WORDS: &str = "talia can put the new one in its place. The Dock restarts, which takes a \
                     few seconds. Everything else in it stays as it is.";
const UPDATE: &str = "Update Dock icon";
const LEAVE: &str = "Leave it";
const UNDER_WAY: &str = "Updating the Dock icon…";
const DONE: &str = "The Dock shows talia's new icon";
const FAILED: &str = "The Dock icon could not be updated";
/// Proven by hand on macOS 15, 26 and 27.
const BY_HAND: &str = "To do it yourself: right-click talia in the Dock and choose Options > Keep in \
                       Dock. Quit talia and open it again. Then choose Options > Keep in Dock once \
                       more.";
const READ: &str = "OK";

/// The message on a server's screen.
#[derive(Debug, Default)]
pub(super) struct Message {
    tells: Option<u64>,
    /// It was pressed, or put away.
    left: Option<bool>,
}

enum Heard {
    Looked(Result<Seen, String>),
    Renewed(Result<(), String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Says {
    Old,
    UnderWay,
    /// Under way, and the person has closed the message: only the end is said.
    Unseen,
    Failed,
}

#[derive(Default)]
pub struct State {
    dock: Option<(Dock, PathBuf)>,
    since: Option<Millis>,
    heard: Option<(Sender<Heard>, Receiver<Heard>)>,
    says: Option<Says>,
    /// Where it stands: the server and the number of the message.
    told: Option<(String, u64)>,
}

impl Main {
    /// The person closed or pressed a message.
    pub(super) fn dock_notice_left(&mut self, id: u64, pressed: bool) {
        if self.dock_says.tells == Some(id) {
            self.dock_says.left = Some(pressed);
        }
    }
}

impl App {
    /// Finds out whether the Dock has the old icon of the app at `app`. `since`: when talia was
    /// first on this computer.
    pub fn look_at_dock(&mut self, dock: Dock, app: PathBuf, since: Option<Millis>) {
        let is_settled = self.store.device().kept(SETTLED).is_some();
        if is_settled || !Seen::may_be_old(since) {
            return;
        }
        self.dock_icon.since = since;
        self.dock_icon.dock = Some((dock, app));
        self.dock_job(|dock, app| Heard::Looked(dock.look(app)));
    }

    /// For a picture: no Dock is asked.
    pub(crate) fn show_dock_icon(&mut self, failed: bool) {
        self.dock_icon.says = Some(if failed { Says::Failed } else { Says::Old });
    }

    fn dock_job(&mut self, work: impl FnOnce(&Dock, &PathBuf) -> Heard + Send + 'static) {
        let Some((dock, app)) = self.dock_icon.dock.clone() else {
            return;
        };
        let (tell, _) = self.dock_icon.heard.get_or_insert_with(mpsc::channel);
        let (tell, waker) = (tell.clone(), self.waker.clone());
        std::thread::spawn(move || {
            if tell.send(work(&dock, &app)).is_ok()
                && let Some(waker) = waker
            {
                waker();
            }
        });
    }

    fn settle_dock_icon(&mut self) {
        // What cannot be kept is asked again after the next start.
        let _ = self.store.change_device(SETTLED, |_| json!(true));
    }

    /// After the servers were heard, and before the messages are drawn.
    pub(super) fn tend_dock_icon(&mut self) -> bool {
        let heard = { self.dock_icon.heard.as_ref() }.and_then(|(_, heard)| heard.try_recv().ok());
        let mut changed = heard.is_some();
        match heard {
            Some(Heard::Looked(Ok(seen))) => {
                if seen.is_old(self.dock_icon.since) {
                    self.dock_icon.says = Some(Says::Old);
                }
            }
            Some(Heard::Looked(Err(why))) => eprintln!("talia: the Dock was not read: {why}"),
            Some(Heard::Renewed(Ok(()))) => {
                self.settle_dock_icon();
                self.dock_icon.says = None;
                self.replace_dock_notice(Notice::success(DONE));
            }
            Some(Heard::Renewed(Err(why))) => {
                eprintln!("talia: the Dock icon was not updated: {why}");
                self.dock_icon.says = Some(Says::Failed);
                self.replace_dock_notice(says(Says::Failed));
            }
            None => {}
        }
        changed |= self.hear_dock_message();
        changed | self.tell_of_dock()
    }

    /// What the person did with the message.
    fn hear_dock_message(&mut self) -> bool {
        let Some((server, id)) = self.dock_icon.told.clone() else {
            return false;
        };
        let main = self.server_mut(&server);
        let main = main.filter(|main| main.dock_says.tells == Some(id));
        let Some(main) = main else {
            // It went with its screen, and is said again.
            self.dock_icon.told = None;
            return false;
        };
        let left = main.dock_says.left.take();
        if left.is_none() && main.has_notice(id) {
            return false;
        }
        main.dock_says = Message::default();
        self.dock_icon.told = None;
        match (left, self.dock_icon.says) {
            (Some(true), Some(Says::Old)) => {
                self.dock_icon.says = Some(Says::UnderWay);
                self.dock_job(|dock, app| Heard::Renewed(dock.renew(app)));
            }
            (Some(_), Some(Says::UnderWay)) => self.dock_icon.says = Some(Says::Unseen),
            (None, _) => {}
            (Some(_), _) => {
                self.dock_icon.says = None;
                self.settle_dock_icon();
            }
        }
        true
    }

    fn tell_of_dock(&mut self) -> bool {
        match self.dock_icon.says {
            None | Some(Says::Unseen) => false,
            Some(_) if self.dock_icon.told.is_some() => false,
            Some(what) => self.say_of_dock(says(what)),
        }
    }

    fn say_of_dock(&mut self, notice: Notice) -> bool {
        let server = self.shown_server().to_owned();
        let Some(main) = self.main_mut() else {
            return false;
        };
        let id = main.notify(notice);
        main.dock_says = Message {
            tells: Some(id),
            left: None,
        };
        self.dock_icon.told = Some((server, id));
        true
    }

    /// The end of what was under way, in the place of its message.
    fn replace_dock_notice(&mut self, notice: Notice) {
        let told = self.dock_icon.told.clone();
        let stands = told.and_then(|(server, id)| {
            let main = self.server_mut(&server)?;
            (main.dock_says.tells == Some(id) && main.has_notice(id)).then_some((main, id))
        });
        match stands {
            Some((main, id)) => main.replace_notice(id, notice),
            None => {
                self.say_of_dock(notice);
            }
        }
        if self.dock_icon.says.is_none() {
            self.dock_icon.told = None;
        }
    }
}

fn says(what: Says) -> Notice {
    let notice = match what {
        // The buttons are heard where all servers are ([`App::hear_dock_message`]).
        Says::Old => Notice::info(TITLE)
            .text(WORDS)
            .action(UPDATE, |_| {})
            .other(LEAVE, |_| {}),
        Says::UnderWay | Says::Unseen => Notice::loading(UNDER_WAY),
        // With a button it stays on the screen it was said on, and is not said a second time.
        Says::Failed => Notice::warning(FAILED).text(BY_HAND).action(READ, |_| {}),
    };
    notice.stays().naming_servers().said_again()
}
