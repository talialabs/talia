//! The About page: the `talia` command of the terminal, and the list of licences.

use std::path::PathBuf;

use rune::TextEdit;
use talia_native_client::command_link::{self, PathLine, State as Command, Status};

use super::App;
use super::notices::Notice;
use super::settings::Page;

/// The computer the command is for. A test and a scene have none until they say one, so neither
/// ever looks at the home of whoever runs it.
#[derive(Clone, Debug)]
pub struct Computer {
    pub home: PathBuf,
    /// The program this app uses.
    pub program: PathBuf,
    pub path: Option<String>,
    /// `$SHELL`.
    pub shell: Option<String>,
}

#[derive(Default)]
pub struct State {
    pub computer: Option<Computer>,
    /// Read when the page is opened and after a press.
    pub command: Option<Status>,
    /// The line for the `PATH` was copied from the page that is open.
    pub path_copied: bool,
    /// The list of licences is shown in the page's place.
    pub licenses: bool,
    pub query: TextEdit,
    /// The entry whose notice is open.
    pub open: Option<String>,
}

impl App {
    fn about_is_open(&mut self) -> bool {
        self.main_mut()
            .is_some_and(|main| main.own_settings_page() == Some(Page::About))
    }

    /// Reads how the command stands when the page comes up, and forgets what was looked at when
    /// it goes. True when there is something new to draw.
    pub(super) fn about_tick(&mut self) -> bool {
        if !self.about_is_open() {
            let was = self.about.command.take().is_some() || self.about.licenses;
            self.close_licenses();
            self.about.path_copied = false;
            return was;
        }
        if self.about.command.is_some() || self.about.computer.is_none() {
            return false;
        }
        self.read_command();
        true
    }

    /// The app knows a program of talia to make the command for.
    pub(crate) fn offers_command(&self) -> bool {
        cfg!(unix) && self.about.computer.is_some()
    }

    fn read_command(&mut self) {
        self.about.command = (self.about.computer.as_ref())
            .filter(|_| cfg!(unix))
            .map(|one| command_link::status(&one.home, &one.program, one.path.as_deref()));
    }

    /// The button of the command's row: installs it, or removes it.
    pub fn press_command(&mut self) {
        #[cfg(unix)]
        {
            let Some(computer) = self.about.computer.clone() else {
                return;
            };
            let installed = (self.about.command.as_ref())
                .is_some_and(|status| status.state == Command::Installed);
            let done = if installed {
                command_link::remove(&computer.home, &computer.program)
            } else {
                command_link::install(&computer.home, &computer.program)
            };
            self.read_command();
            if let Err(why) = done
                && let Some(main) = self.main_mut()
            {
                let title = if installed {
                    "Could not remove talia"
                } else {
                    "Could not install talia"
                };
                main.notify(Notice::error(title).text(why.to_string()));
            }
        }
    }

    /// The line that puts the command's folder on the `PATH`, for the shell of this computer.
    pub(crate) fn path_line(&self) -> Option<PathLine> {
        let computer = self.about.computer.as_ref()?;
        let shell = computer.shell.as_deref();
        Some(command_link::path_line(shell, cfg!(target_os = "macos")))
    }

    pub fn open_licenses(&mut self) {
        self.about.licenses = true;
    }

    pub fn close_licenses(&mut self) {
        self.about.licenses = false;
        self.about.query = TextEdit::default();
        self.about.open = None;
    }

    pub fn toggle_license(&mut self, id: &str) {
        self.about.open = (self.about.open.as_deref() != Some(id)).then(|| id.to_owned());
    }
}
