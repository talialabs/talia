//! "Rename environment" (`RenameEnvironmentDialog.tsx`): the name a server says it has, which
//! every device then shows. An empty one gives it its machine's name again.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;

use rune::TextEdit;
use serde_json::json;
use talia_native_client::Call;
use talia_native_client::access;
use talia_native_client::commits;
use talia_native_client::connection::State as Connection;
use talia_native_client::settings;

use super::{App, Main};

/// The longest a name can be (`ENVIRONMENT_NAME_MAX_LENGTH`).
const LONGEST: usize = 64;

/// The dialog while it is up.
pub struct Renaming {
    environment: String,
    text: TextEdit,
    /// The name the field was filled with.
    filled: String,
    /// What stands in the field was typed, and no longer follows the server's name.
    typed: bool,
    sent: Rc<RefCell<Sent>>,
}

/// What became of "Save". The server answers the screen of its own machine, which may not be
/// the one that is shown.
#[derive(Default)]
enum Sent {
    #[default]
    Not,
    Asked,
    Saved,
    Failed(String),
}

impl Renaming {
    /// Nothing was typed: the field says what the server is called now.
    fn follows(&self) -> bool {
        !self.typed && self.text.text == self.filled
    }
}

/// The dialog, as it is drawn.
pub(crate) struct Shown<'a> {
    pub text: Cow<'a, TextEdit>,
    /// Why this machine cannot be renamed now.
    pub blocked: Option<&'static str>,
    pub saving: bool,
    pub can_save: bool,
    pub failed: Option<String>,
}

impl App {
    /// What the machine is called now.
    fn called(&self, environment: &str) -> String {
        let screen = self.screen_of(environment);
        let known = || (self.machines.known.iter()).find(|one| one.environment_id == environment);
        screen.map_or_else(
            || known().map_or_else(String::new, |one| one.label.clone()),
            |main| main.environment.clone(),
        )
    }

    /// Opens "Rename environment" for a paired server.
    pub fn ask_to_rename(&mut self, environment: &str) {
        self.machines.open = false;
        let filled = self.called(environment);
        self.renaming = Some(Renaming {
            environment: environment.to_owned(),
            text: TextEdit::new(filled.clone()),
            filled,
            typed: false,
            sent: Rc::default(),
        });
    }

    /// The same for the server that is shown.
    pub fn ask_to_rename_shown(&mut self) {
        if let Some(shown) = self.machines.current.clone() {
            self.ask_to_rename(&shown);
        }
    }

    pub fn close_rename(&mut self) {
        self.renaming = None;
    }

    pub(crate) fn rename_text(&mut self) -> &mut TextEdit {
        // What is about to be typed goes over the name as it is drawn. This is asked for more than
        // once for a letter, so what has changed is left alone.
        let now = (self.renaming.as_ref())
            .filter(|one| one.follows())
            .map(|one| self.called(&one.environment));
        if let (Some(renaming), Some(now)) = (&mut self.renaming, now)
            && now != renaming.filled
        {
            renaming.text = TextEdit::new(now.clone());
            renaming.filled = now;
        }
        // Asked for only while the dialog's field is drawn.
        match &mut self.renaming {
            Some(renaming) => &mut renaming.text,
            None => &mut self.nowhere,
        }
    }

    pub(crate) fn rename_typed(&mut self) {
        let Some(renaming) = &mut self.renaming else {
            return;
        };
        renaming.typed = true;
        // As a field with a longest length: what is over it is not taken.
        let text = &renaming.text.text;
        let mut units = 0;
        let cut = text.char_indices().find(|(_, one)| {
            units += one.len_utf16();
            units > LONGEST
        });
        if let Some((at, _)) = cut {
            renaming.text = TextEdit::new(text[..at].to_owned());
        }
    }

    fn blocked(&self, environment: &str) -> Option<&'static str> {
        let screen = self.screen_of(environment).filter(|main| {
            matches!(main.view.connection, Connection::Connected { .. })
                && main.server_config().loaded()
        });
        let Some(main) = screen else {
            return Some("Connect to this environment to rename it.");
        };
        let config = main.server_config().value();
        if config["environment"]["capabilities"]["environmentName"] != true {
            Some("Update talia on this environment to rename it.")
        } else if main.may(access::WRITE) == Some(false) {
            Some("Your session on this environment cannot change its settings.")
        } else {
            None
        }
    }

    /// The dialog, unless it is done with.
    #[must_use]
    pub(crate) fn rename_shown(&self) -> Option<Shown<'_>> {
        let renaming = self.renaming.as_ref()?;
        let (saving, failed) = match &*renaming.sent.borrow() {
            Sent::Not => (false, None),
            Sent::Asked => (true, None),
            Sent::Saved => return None,
            Sent::Failed(why) => (false, Some(why.clone())),
        };
        let blocked = self.blocked(&renaming.environment);
        let changed =
            renaming.typed && renaming.text.text.trim() != self.called(&renaming.environment);
        // A name that was not typed follows a rename made elsewhere.
        let called = self.called(&renaming.environment);
        let text = if renaming.follows() && called != renaming.filled {
            Cow::Owned(TextEdit::new(called))
        } else {
            Cow::Borrowed(&renaming.text)
        };
        Some(Shown {
            text,
            blocked,
            saving,
            can_save: !saving && blocked.is_none() && changed,
            failed,
        })
    }

    /// "Save": the server takes the name, and the dialog closes when it has.
    pub fn save_rename(&mut self) {
        if !self.rename_shown().is_some_and(|shown| shown.can_save) {
            return;
        }
        let Some(renaming) = &self.renaming else {
            return;
        };
        let environment = renaming.environment.clone();
        let name = renaming.text.text.trim().to_owned();
        let sent = renaming.sent.clone();
        let called = self.called(&environment);
        *sent.borrow_mut() = Sent::Asked;
        let Some(main) = self.screen_of_mut(&environment) else {
            return;
        };
        let call = Call::change(
            settings::UPDATE,
            json!({"patch": {"environmentName": name}}),
        );
        main.call(call, move |main: &mut Main, answer| {
            *sent.borrow_mut() = match answer {
                Ok(settings) => {
                    main.settings_saved(settings);
                    Sent::Saved
                }
                Err(refusal) => Sent::Failed(format!(
                    "Setting not saved. Could not save on {called}: {}",
                    commits::refusal_words(&refusal)
                )),
            };
        });
    }
}

impl Main {
    /// The server says what it is called. `before` is what it said last on this screen.
    pub(super) fn heard_name(&mut self, before: Option<String>) {
        let label = &self.server_config().value()["environment"]["label"];
        let Some(label) = label.as_str().filter(|label| !label.is_empty()) else {
            return;
        };
        // A made-up screen has a name of its own until its server says another.
        let live = matches!(self.server, super::Server::Live(_));
        let renamed = before.is_some_and(|before| before != label);
        if !(live || renamed) || label == self.environment {
            return;
        }
        self.environment = label.to_owned();
        if let Some((store, environment)) = self.kept_at()
            && let Err(error) = store.rename(environment, &self.environment)
        {
            self.settings_failed(format!("The new name was not kept: {error}"));
        }
    }
}
