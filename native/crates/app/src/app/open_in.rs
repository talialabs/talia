//! "Open in …" of the open thread's folder (the web app's `OpenInPicker.tsx`): in an editor of the
//! server's machine where that is this computer, and else in an editor of this computer over SSH
//! (`talia_native_client::remote_open`).

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::io;
use std::process::{Command, Stdio};
use std::rc::Rc;

use talia_native_client::outside;
use talia_native_client::remote_open::{self, Host, Reach};
use talia_native_client::ssh::Target;

use super::{App, Main};
use crate::app::notices::Notice;

/// Starts the program that opens a link, with its arguments.
pub type Launch = Rc<dyn Fn(&'static str, Vec<OsString>) -> io::Result<()>>;

/// What this computer has for a folder of another one. The app has it; a picture or a test starts
/// no program unless it gives its own.
pub struct EditorsHere {
    pub installed: Vec<(&'static str, &'static str)>,
    pub launch: Launch,
    /// A link was handed over in this run.
    opened: Cell<bool>,
}

impl EditorsHere {
    #[must_use]
    pub fn new(installed: Vec<(&'static str, &'static str)>, launch: Launch) -> Self {
        Self {
            installed,
            launch,
            opened: Cell::new(false),
        }
    }
}

/// The editors of this computer, and links opened as the system opens them. `failed` is told where
/// the program that opens one did not.
#[must_use]
pub fn system(failed: impl Fn() + Clone + Send + 'static) -> Rc<EditorsHere> {
    let installed = remote_open::installed(std::env::var_os("PATH").as_deref());
    let launch = move |program, arguments: Vec<OsString>| {
        let mut child = Command::new(program)
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let failed = failed.clone();
        std::thread::spawn(move || {
            if child.wait().is_ok_and(|status| !status.success()) {
                failed();
            }
        });
        Ok(())
    };
    Rc::new(EditorsHere::new(installed, Rc::new(launch)))
}

#[derive(Default)]
pub(crate) struct State {
    /// How the app reaches this server's machine, where that is over SSH.
    pub(crate) ssh: Option<Target>,
    pub(crate) here: Option<Rc<EditorsHere>>,
    /// Whether the server with this id and data has this computer's files. It reads a file.
    files: RefCell<Option<(String, String, bool)>>,
}

impl App {
    /// Gives every server's screen, and those to come, what this computer opens folders with.
    pub fn give_editors_here(&mut self, here: Rc<EditorsHere>) {
        for main in self.machines.every_parked() {
            main.open_in.here = Some(here.clone());
        }
        if let Some(main) = self.main_mut() {
            main.open_in.here = Some(here.clone());
        }
        self.editors_here = Some(here);
    }

    /// The program that was to open a link has failed.
    pub fn link_not_opened(&mut self) {
        if let Some(main) = self.main_mut() {
            let said = "No program of this computer opened the link to the editor.";
            main.notify(Notice::error("Unable to open").text(said));
        }
    }
}

impl Main {
    fn has_these_files_kept(&self) -> bool {
        let config = self.server_config().value();
        let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_owned();
        let id = text(&config["environment"]["environmentId"]);
        let data = text(&config["keybindingsConfigPath"]);
        let mut kept = self.open_in.files.borrow_mut();
        match &*kept {
            Some((of, at, here)) if *of == id && *at == data => *here,
            _ => {
                let here = outside::data_is_here(config);
                *kept = Some((id, data, here));
                here
            }
        }
    }

    /// Which computer's editors open this server's folders.
    #[must_use]
    pub fn folder_reach(&self) -> Reach {
        remote_open::reach(
            self.has_these_files_kept(),
            self.open_in.ssh.as_ref(),
            &self.origin,
            self.server_config().value(),
        )
    }

    /// The editors that "Open in …" offers for the open thread's folder, by id and name.
    #[must_use]
    pub fn folder_editors(&self) -> Vec<(&'static str, &'static str)> {
        match self.folder_reach() {
            Reach::Here => self.editors(),
            Reach::Nowhere => Vec::new(),
            Reach::Over(_) => match &self.open_in.here {
                Some(here) => here.installed.clone(),
                None => remote_open::installed(None),
            },
        }
    }

    /// Why the folder cannot be opened from here at all.
    #[must_use]
    pub fn folder_unreachable(&self) -> Option<String> {
        (self.folder_reach() == Reach::Nowhere)
            .then(|| format!("No SSH route to {}", self.environment))
    }

    /// What the picker says until a folder was first opened over SSH.
    #[must_use]
    pub fn folder_hint(&self) -> Option<String> {
        let opened = self
            .open_in
            .here
            .as_ref()
            .is_some_and(|here| here.opened.get());
        (matches!(self.folder_reach(), Reach::Over(_)) && !opened)
            .then(|| format!("Opens over SSH. Needs your key on {}", self.environment))
    }

    /// Opens the file at `full` of the host: in an editor of the host where that is this computer,
    /// and else in one of this computer.
    pub(super) fn open_file_there(&mut self, full: String, editor: &'static str, failed: String) {
        match self.folder_reach() {
            Reach::Here => {
                self.used_editor(editor);
                self.open_full(full, editor, false, failed);
            }
            Reach::Over(host) => self.open_over_ssh(&host, &full, editor, true),
            // The list says why, and offers no editor.
            Reach::Nowhere => {}
        }
    }

    pub(super) fn open_over_ssh(
        &mut self,
        host: &Host,
        path: &str,
        editor: &'static str,
        is_file: bool,
    ) {
        let failed = |main: &mut Main, why: String| {
            main.notify(Notice::error("Unable to open").text(why));
        };
        let Some(url) = remote_open::url(editor, host, path, is_file) else {
            let why = format!("\"{}\" is not a name that can be given to ssh.", host.name);
            return failed(self, why);
        };
        let Some(here) = self.open_in.here.clone() else {
            return failed(self, "Editor opening is unavailable.".to_owned());
        };
        let (program, arguments) = remote_open::command(&url);
        match (here.launch)(program, arguments) {
            Ok(()) => {
                here.opened.set(true);
                self.used_editor(editor);
            }
            Err(error) => failed(self, format!("{program}: {error}")),
        }
    }
}
