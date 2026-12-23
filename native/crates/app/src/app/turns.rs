//! What is done with a turn: plan mode, compacting, the queue, going back, forks: the state, and what
//! changes it.

use std::collections::HashMap;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::commands::{self, Delivery};
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;
use talia_native_client::turns::compact::{self, Asking};
use talia_native_client::turns::plan;

use super::Main;

#[derive(Default)]
pub struct State {
    /// The plan whose list of actions is open, by its item.
    pub plan_menu: Option<String>,
    pub plan_save: Option<PlanSave>,
    /// The path last saved to, offered again.
    saved_path: String,
    /// What the last action on a plan did, by item, and whether it failed.
    pub(super) plan_said: HashMap<String, (String, bool)>,
    /// A request to compact is on its way.
    compacting: bool,
}

/// The question where in the workspace to save a plan.
pub struct PlanSave {
    item: String,
    /// The folder it is saved under, of the thread that was open when it was asked.
    pub root: String,
    contents: String,
    /// The file's name, offered.
    pub name: String,
    pub path: TextEdit,
    pub saving: bool,
    pub error: Option<String>,
}

impl Main {
    /// Why the context cannot be compacted now, in the web app's words. `None` when it can.
    #[must_use]
    pub fn compact_unavailable(&self) -> Option<&'static str> {
        let provider = self
            .selection()
            .and_then(|selection| self.catalog().provider(&selection.instance_id));
        let supported = provider.is_some_and(|provider| {
            let mut commands = provider.provided.machine.commands.iter();
            commands.any(|command| command.name == "compact")
        });
        compact::unavailable(Asking {
            working: self.is_running(),
            pending: self.approvals().next().is_some() || self.question().is_some(),
            supported,
            compactable: self.thread().is_some_and(compact::has_conversation),
            other: self.turns.compacting
                || !matches!(self.view.connection, Connection::Connected { .. }),
        })
    }

    /// Sends `/compact` by itself; what is typed stays.
    pub fn compact(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if self.compact_unavailable().is_some() {
            return;
        }
        let id = self.new_id("command");
        let message = commands::message(&id, &thread, compact::COMMAND, Delivery::Auto);
        self.turns.compacting = true;
        self.call(Call::command(message), |main, answer| {
            main.turns.compacting = false;
            if answer.is_err() {
                main.notice = Some("Failed to compact context.".to_owned());
            }
        });
    }

    fn plan_text(&self, id: &str) -> Option<&str> {
        self.rows.iter().find_map(|entry| match &entry.row {
            Row::Item(item) if item.id == id => match &item.kind {
                Kind::Plan { text, .. } => Some(text.as_str()),
                _ => None,
            },
            _ => None,
        })
    }

    pub fn open_plan_menu(&mut self, id: &str) {
        let same = self.turns.plan_menu.as_deref() == Some(id);
        self.turns.plan_menu = (!same).then(|| id.to_owned());
    }

    /// What "Copy to clipboard" copies; the list is closed.
    pub fn take_plan_to_copy(&mut self) -> Option<String> {
        let id = self.turns.plan_menu.take()?;
        self.plan_text(&id).map(plan::export)
    }

    pub fn download_plan(&mut self, folder: &Path) {
        let Some(id) = self.turns.plan_menu.take() else {
            return;
        };
        let Some(text) = self.plan_text(&id) else {
            return;
        };
        let said = match write_new(folder, &plan::file_name(text), &plan::export(text)) {
            Ok(path) => (format!("Downloaded to {}", path.display()), false),
            Err(error) => (format!("Could not download plan: {error}"), true),
        };
        self.plan_said(id, said);
    }

    fn workspace(&self) -> Option<&str> {
        let cwd = self.thread_row().map(|row| row.cwd.as_str())?;
        (!cwd.is_empty()).then_some(cwd)
    }

    /// Whether "Save to workspace" has somewhere to save.
    #[must_use]
    pub fn can_save_plan(&self) -> bool {
        self.workspace().is_some()
    }

    pub fn ask_where_to_save_plan(&mut self) {
        let Some(id) = self.turns.plan_menu.take() else {
            return;
        };
        let (Some(root), Some(text)) = (self.workspace(), self.plan_text(&id)) else {
            return;
        };
        let name = plan::file_name(text);
        let path = if self.turns.saved_path.is_empty() {
            &name
        } else {
            &self.turns.saved_path
        };
        self.turns.plan_save = Some(PlanSave {
            item: id,
            root: root.to_owned(),
            contents: plan::export(text),
            path: TextEdit::new(path),
            name,
            saving: false,
            error: None,
        });
    }

    /// Not while the file is written.
    pub fn close_plan_save(&mut self) {
        if self
            .turns
            .plan_save
            .as_ref()
            .is_some_and(|save| !save.saving)
        {
            self.turns.plan_save = None;
        }
    }

    pub fn save_plan(&mut self) {
        let Some(save) = &mut self.turns.plan_save else {
            return;
        };
        if save.saving {
            return;
        }
        let path = save.path.text.trim().to_owned();
        if path.is_empty() {
            save.error = Some("Enter a workspace path".to_owned());
            return;
        }
        save.saving = true;
        save.error = None;
        let payload = plan::write_file(&save.root, &path, &save.contents);
        let item = save.item.clone();
        self.turns.saved_path = save.path.text.to_string();
        self.call(
            Call::change("projects.writeFile", payload),
            move |main, answer| main.plan_saved(&item, answer),
        );
    }

    fn plan_saved(&mut self, item: &str, answer: Result<Value, talia_native_client::Refusal>) {
        // One save at a time: the question stays open until the answer is here.
        match answer {
            Ok(saved) => {
                self.turns.plan_save = None;
                let path = saved["relativePath"].as_str().unwrap_or_default();
                let words = format!("Plan saved to workspace: {path}");
                self.plan_said(item.to_owned(), (words, false));
            }
            Err(refusal) => {
                if let Some(save) = &mut self.turns.plan_save {
                    save.saving = false;
                    save.error = Some(format!("Could not save plan. {}", refusal.text));
                }
            }
        }
    }

    fn plan_said(&mut self, item: String, said: (String, bool)) {
        self.turns.plan_said.insert(item, said);
        self.refold();
    }
}

/// Writes a file that was not there, as a browser downloads: `name (1).md` when `name.md` is taken.
fn write_new(folder: &Path, name: &str, contents: &str) -> io::Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let (stem, ending) = name.rsplit_once('.').unwrap_or((name, "md"));
    for number in 0..100 {
        let name = match number {
            0 => name.to_owned(),
            number => format!("{stem} ({number}).{ending}"),
        };
        let path = folder.join(name);
        match std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(contents.as_bytes())?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}
