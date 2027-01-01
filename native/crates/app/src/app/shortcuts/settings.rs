//! The Keybindings page of the settings: what is being searched and changed, and the calls that
//! change a binding. What the lines say is in `talia_native_client::shortcuts::page`.

use std::cell::RefCell;
use std::rc::Rc;

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::shortcuts::page::{self, Row};
use talia_native_client::shortcuts::{self, Stroke, When};
use talia_native_client::{Call, Refusal};

use crate::app::Main;
use crate::app::notices::Notice;

/// The element that has the keyboard while a binding is recorded.
pub const CAPTURE: &str = "keybinding-capture";

/// A change of the bindings that the other servers get too: the call, and the words for one that
/// did not take it.
#[derive(Clone, Debug)]
pub(crate) struct SharedBinding {
    method: &'static str,
    payload: Value,
    verb: &'static str,
    done: &'static str,
}

/// The lines of the table, with what they were made from.
struct Made {
    sent: Value,
    send: String,
    rows: Rc<[Row]>,
}

#[derive(Default)]
pub struct State {
    search: TextEdit,
    edit: Option<Edit>,
    /// The line whose menu is open.
    menu: Option<String>,
    /// The command of the change that was not answered yet.
    saving: Option<String>,
    made: RefCell<Option<Made>>,
}

/// The line that is being changed, or the new one.
pub struct Edit {
    /// The line's id; none for a new binding.
    pub row: Option<String>,
    /// Empty while a new binding has none.
    pub command: String,
    pub key: String,
    pub when: TextEdit,
    /// The next key that is pressed is the binding's.
    pub recording: bool,
    /// The condition's field is shown.
    pub asking_when: bool,
    /// What the commands of a new binding are searched for, while its list is open.
    pub picking: Option<TextEdit>,
    /// The list of the condition's menus that is open.
    pub list: Option<String>,
    /// The condition that a press in the menus was refused for, while the field still says it, and why.
    refused: Option<(String, &'static str)>,
}

impl Edit {
    /// Why the last press in the menus wrote nothing: what it would have written cannot be read back.
    #[must_use]
    pub fn menus_refused(&self) -> Option<&'static str> {
        let (text, why) = self.refused.as_ref()?;
        (**text == *self.when.text).then_some(*why)
    }

    /// The condition as it would be saved, or why it cannot be.
    ///
    /// # Errors
    /// The words under a condition that cannot be read.
    pub fn condition(&self) -> Result<Option<When>, &'static str> {
        page::parse_when(&self.when.text)
    }
}

impl Main {
    /// The lines of the table, for what the server has bound now.
    #[must_use]
    pub fn binding_rows(&self) -> Rc<[Row]> {
        let sent = &self.server_config().value()["keybindings"];
        let send = self.device().value("sendShortcut");
        let send = send.as_str().unwrap_or_default();
        let mut made = self.shortcuts.settings.made.borrow_mut();
        if let Some(made) = &*made
            && &made.sent == sent
            && made.send == send
        {
            return made.rows.clone();
        }
        let mac = cfg!(target_os = "macos");
        let rows: Rc<[Row]> = page::rows(&shortcuts::rules(sent), mac, send)
            .into_iter()
            .filter(|row| page::listed(&row.command))
            .collect::<Vec<_>>()
            .into();
        *made = Some(Made {
            sent: sent.clone(),
            send: send.to_owned(),
            rows: rows.clone(),
        });
        rows
    }

    #[must_use]
    pub fn binding_search(&self) -> &TextEdit {
        &self.shortcuts.settings.search
    }

    pub fn binding_search_mut(&mut self) -> &mut TextEdit {
        &mut self.shortcuts.settings.search
    }

    pub fn clear_binding_search(&mut self) {
        self.shortcuts.settings.search.replace_text("");
    }

    #[must_use]
    pub fn binding_edit(&self) -> Option<&Edit> {
        self.shortcuts.settings.edit.as_ref()
    }

    pub fn binding_edit_mut(&mut self) -> Option<&mut Edit> {
        self.shortcuts.settings.edit.as_mut()
    }

    /// The command whose change is on its way.
    #[must_use]
    pub fn saving_binding(&self) -> Option<&str> {
        self.shortcuts.settings.saving.as_deref()
    }

    #[must_use]
    pub fn binding_menu(&self) -> Option<&str> {
        self.shortcuts.settings.menu.as_deref()
    }

    pub fn toggle_binding_menu(&mut self, id: &str) {
        let menu = &mut self.shortcuts.settings.menu;
        *menu = (menu.as_deref() != Some(id)).then(|| id.to_owned());
    }

    pub fn close_binding_menu(&mut self) {
        self.shortcuts.settings.menu = None;
    }

    fn row(&self, id: &str) -> Option<Row> {
        self.binding_rows()
            .iter()
            .find(|row| row.id() == id)
            .cloned()
    }

    /// Begins to change a line: its keys are recorded, or with `when` its condition is typed.
    pub fn change_binding(&mut self, id: &str, when: bool) {
        let Some(row) = self.row(id) else {
            return;
        };
        self.shortcuts.settings.menu = None;
        let same = |edit: &&mut Edit| edit.row.as_deref() == Some(id);
        if let Some(edit) = self.shortcuts.settings.edit.as_mut().filter(same) {
            edit.recording = !when;
            edit.asking_when |= when;
            return;
        }
        let kept = row.kept_when();
        self.shortcuts.settings.edit = Some(Edit {
            row: Some(id.to_owned()),
            command: row.command,
            key: row.key,
            when: TextEdit::new(kept),
            recording: !when,
            asking_when: when,
            picking: None,
            list: None,
            refused: None,
        });
    }

    /// "Add keybinding": the list of commands is open at once.
    pub fn add_binding(&mut self) {
        self.shortcuts.settings.menu = None;
        self.shortcuts.settings.edit = Some(Edit {
            row: None,
            command: String::new(),
            key: String::new(),
            when: TextEdit::default(),
            recording: false,
            asking_when: false,
            picking: Some(TextEdit::default()),
            list: None,
            refused: None,
        });
    }

    /// A press in the menus of the condition: it is read from the field, changed and written
    /// back, as one step that can be undone there. A field that cannot be read is left as it
    /// is, as is one whose new words could not be read back.
    pub fn change_condition(&mut self, change: impl FnOnce(Option<When>) -> Option<When>) {
        let Some(edit) = self.binding_edit_mut() else {
            return;
        };
        edit.list = None;
        let Ok(node) = edit.condition() else {
            return;
        };
        let next = change(node);
        let words = page::kept(next.as_ref());
        let read = page::parse_when(&words);
        if read == Ok(next) {
            edit.refused = None;
            edit.when.replace_text_recorded(words);
        } else {
            let why = match read {
                Err(page::LONG_WHEN) => "That would be longer than 256 characters.",
                _ => "Too many levels inside each other for the menus.",
            };
            edit.refused = Some((edit.when.text.to_string(), why));
        }
    }

    pub fn toggle_condition_list(&mut self, id: &str) {
        if let Some(edit) = self.binding_edit_mut() {
            edit.list = (edit.list.as_deref() != Some(id)).then(|| id.to_owned());
        }
    }

    pub fn close_condition_list(&mut self) {
        if let Some(edit) = self.binding_edit_mut() {
            edit.list = None;
        }
    }

    /// Leaves the line as it was.
    pub fn cancel_binding(&mut self) {
        self.shortcuts.settings.edit = None;
    }

    /// The command of the new binding.
    pub fn pick_binding_command(&mut self, command: &str) {
        if let Some(edit) = self.binding_edit_mut() {
            command.clone_into(&mut edit.command);
            edit.picking = None;
        }
    }

    /// A press while a binding is recorded. Escape alone leaves the keys as they were; a new
    /// binding is given up.
    pub(crate) fn record_key(&mut self, stroke: Stroke) {
        let bare = !(stroke.meta || stroke.ctrl || stroke.shift || stroke.alt);
        let row = self
            .binding_edit()
            .and_then(|edit| edit.row.clone())
            .and_then(|id| self.row(&id));
        let Some(edit) = self.binding_edit_mut() else {
            return;
        };
        if bare && stroke.key == "Escape" {
            match row {
                Some(row) if edit.asking_when || *edit.when.text != *row.kept_when() => {
                    edit.key = row.key;
                    edit.recording = false;
                }
                _ => self.cancel_binding(),
            }
            return;
        }
        let mac = cfg!(target_os = "macos");
        let Some(key) = page::recorded(stroke, mac) else {
            return;
        };
        edit.key = key;
        edit.recording = false;
        // A binding for a line without one brings back the condition it had by default.
        if let Some(row) = row
            && row.unassigned
            && &*edit.when.text == "false"
        {
            edit.when.replace_text(row.default_when);
        }
    }

    /// Whether the line that is changed differs from what is bound.
    #[must_use]
    pub fn binding_changed(&self) -> bool {
        let Some(edit) = self.binding_edit() else {
            return false;
        };
        let Some(row) = edit.row.as_deref().and_then(|id| self.row(id)) else {
            return true;
        };
        let when = edit.condition().map(|node| page::words(node.as_ref()));
        edit.key != row.key || when.as_deref() != Ok(row.when.as_str())
    }

    /// Whether "Save" can be pressed.
    #[must_use]
    pub fn binding_can_be_saved(&self) -> bool {
        let free = self.saving_binding().is_none();
        let edit = self.binding_edit();
        free && edit.is_some_and(|edit| {
            !edit.command.is_empty() && !edit.key.trim().is_empty() && edit.condition().is_ok()
        })
    }

    /// "Save" on the line that is changed.
    pub fn save_binding(&mut self) {
        if !self.binding_can_be_saved() {
            return;
        }
        let Some(edit) = self.binding_edit() else {
            return;
        };
        let row = edit.row.as_deref().and_then(|id| self.row(id));
        let Ok(when) = edit.condition() else {
            return;
        };
        let replace = row.as_ref().filter(|row| row.binding.is_some());
        let payload = page::upsert(
            &edit.command,
            &edit.key,
            &page::kept(when.as_ref()),
            replace,
        );
        let command = edit.command.clone();
        self.send_binding(command, "server.upsertKeybinding", payload, "save", "saved");
    }

    /// "Reset to default".
    pub fn reset_binding(&mut self, id: &str) {
        let row = self.row(id);
        let Some((row, key)) = row.and_then(|row| Some((row.clone(), row.default_key?))) else {
            return;
        };
        let payload = page::upsert(&row.command, &key, &row.default_when, Some(&row));
        self.send_binding(
            row.command,
            "server.upsertKeybinding",
            payload,
            "save",
            "saved",
        );
    }

    /// "Unassign": a default is kept with a condition that never holds.
    pub fn unassign_binding(&mut self, id: &str) {
        let Some(row) = self.row(id) else {
            return;
        };
        let payload = page::upsert(&row.command, &row.key, "false", Some(&row));
        self.send_binding(
            row.command,
            "server.upsertKeybinding",
            payload,
            "save",
            "saved",
        );
    }

    /// "Remove".
    pub fn remove_binding(&mut self, id: &str) {
        let Some(row) = self.row(id) else {
            return;
        };
        let payload = page::remove(&row);
        self.send_binding(
            row.command,
            "server.removeKeybinding",
            payload,
            "remove",
            "removed",
        );
    }

    fn send_binding(
        &mut self,
        command: String,
        method: &'static str,
        payload: Value,
        verb: &'static str,
        done: &'static str,
    ) {
        if self.shortcuts.settings.saving.is_some() {
            return;
        }
        self.shortcuts.settings.menu = None;
        self.shortcuts.settings.saving = Some(command);
        // What is being changed when the answer comes may be another line.
        let edited = self.binding_edit().map(|edit| edit.row.clone());
        // The page is about every server, unless one is picked.
        self.share_binding(SharedBinding {
            method,
            payload: payload.clone(),
            verb,
            done,
        });
        self.call(Call::change(method, payload), move |main, answer| {
            main.shortcuts.settings.saving = None;
            match answer {
                Ok(answer) => {
                    main.bindings_answered(&answer);
                    if main.binding_edit().map(|edit| edit.row.clone()) == edited {
                        main.cancel_binding();
                    }
                }
                Err(refusal) => {
                    let title = match main.settings_go_to() {
                        [] => format!("Unable to {verb} keybinding"),
                        _ => format!("Unable to {verb} keybinding on {}", main.environment),
                    };
                    main.notify(Notice::error(title).text(not_done(&refusal, done)));
                }
            }
        });
    }

    /// Makes a change of the bindings that was made on the page of another server.
    pub(crate) fn take_shared_binding(&mut self, change: SharedBinding) {
        let SharedBinding {
            method,
            payload,
            verb,
            done,
        } = change;
        self.call(
            Call::change(method, payload),
            move |main, answer| match answer {
                Ok(answer) => main.bindings_answered(&answer),
                Err(refusal) => {
                    let title = format!("Unable to {verb} keybinding");
                    main.refuse_shared(title, not_done(&refusal, done));
                }
            },
        );
    }

    /// The server says it again to whoever follows its configuration.
    fn bindings_answered(&mut self, answer: &Value) {
        if answer["keybindings"].is_array() && answer["overridesOnly"] != true {
            self.configured(&serde_json::json!({"type": "keybindingsUpdated",
                "payload": {"keybindings": answer["keybindings"]}}));
        }
    }
}

fn not_done(refusal: &Refusal, done: &str) -> String {
    if refusal.text.is_empty() {
        format!("The keybinding was not {done}.")
    } else {
        refusal.text.clone()
    }
}
