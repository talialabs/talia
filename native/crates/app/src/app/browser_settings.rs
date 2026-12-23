//! The browser settings that are not a switch or a choice over one value: a new tab's size, the
//! fields of the settings page, and telling the server the recordings' frame rate.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::browser_settings::{self, CUSTOM_URL, VIEWPORT};
use talia_native_client::client::NOT_REACHED;
use talia_native_client::connection::State as Connection;

use super::Main;
use crate::app::notices::Notice;

/// The longest custom search address the web app keeps.
const URL_MAX: usize = 2048;

#[derive(Default)]
pub struct State {
    url: Draft,
    width: Draft,
    height: Draft,
    /// What the server was last told on this connection.
    reported: Option<Value>,
    pub profiles: super::browser_settings_profiles::State,
}

#[derive(Default)]
struct Draft {
    edit: TextEdit,
    /// Typed and not yet kept.
    dirty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Url,
    Width,
    Height,
}

impl State {
    fn draft(&mut self, field: Field) -> &mut Draft {
        match field {
            Field::Url => &mut self.url,
            Field::Width => &mut self.width,
            Field::Height => &mut self.height,
        }
    }
}

impl Main {
    #[must_use]
    pub fn browser_field(&self, field: Field) -> &TextEdit {
        match field {
            Field::Url => &self.browser_settings.url.edit,
            Field::Width => &self.browser_settings.width.edit,
            Field::Height => &self.browser_settings.height.edit,
        }
    }

    pub(crate) fn browser_field_mut(&mut self, field: Field) -> &mut TextEdit {
        &mut self.browser_settings.draft(field).edit
    }

    pub fn browser_typed(&mut self, field: Field) {
        self.browser_settings.draft(field).dirty = true;
    }

    /// Keeps what was typed; what cannot be a value goes back.
    pub fn commit_browser_field(&mut self, field: Field) {
        let draft = self.browser_settings.draft(field);
        if !std::mem::take(&mut draft.dirty) {
            return;
        }
        let typed = draft.edit.text.trim().to_owned();
        match field {
            Field::Url if typed.chars().count() <= URL_MAX => {
                self.keep_preference(CUSTOM_URL, typed.into());
            }
            Field::Url => {}
            Field::Width | Field::Height => {
                let now = browser_settings::viewport(self.device());
                if let Some(size) = browser_settings::sized(&now, &typed, field == Field::Width) {
                    self.keep_preference(VIEWPORT, size);
                }
            }
        }
        self.sync_browser_fields();
    }

    pub(super) fn commit_browser_fields(&mut self) {
        self.commit_profile_names();
        for field in [Field::Url, Field::Width, Field::Height] {
            self.commit_browser_field(field);
        }
    }

    /// Drops what was typed. False when nothing was.
    pub fn revert_browser_field(&mut self, field: Field) -> bool {
        let dirty = std::mem::take(&mut self.browser_settings.draft(field).dirty);
        self.sync_browser_fields();
        dirty
    }

    /// Gives every field what holds now, but for one that is being typed in.
    pub(super) fn sync_browser_fields(&mut self) {
        let size = browser_settings::viewport(self.device()).size();
        let said = [
            (
                Field::Url,
                self.device()
                    .value(CUSTOM_URL)
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            ),
            (
                Field::Width,
                size.map_or_else(String::new, |s| s.0.to_string()),
            ),
            (
                Field::Height,
                size.map_or_else(String::new, |s| s.1.to_string()),
            ),
        ];
        self.sync_profile_names();
        for (field, said) in said {
            let draft = self.browser_settings.draft(field);
            if !draft.dirty && draft.edit.text != said {
                draft.edit.replace_text(said);
            }
        }
    }

    /// A choice of the list of sizes.
    pub fn choose_browser_size(&mut self, choice: &str) {
        let now = browser_settings::viewport(self.device());
        if let Some(value) = browser_settings::chosen(&now, choice) {
            self.commit_browser_fields();
            self.keep_preference(VIEWPORT, value);
        }
    }

    pub fn turn_browser_size(&mut self) {
        let value = browser_settings::turned(&browser_settings::viewport(self.device()));
        self.keep_preference(VIEWPORT, value);
    }

    /// The size that is chosen for new tabs goes back to filling the panel.
    pub fn reset_browser_size(&mut self) {
        self.keep_preference(VIEWPORT, Value::Null);
    }

    /// Tells a server with a browser the profiles and the frame rate, once for each value and
    /// connection. A refusal is said, and the next connection or change tries again.
    pub(crate) fn report_browser_settings(&mut self) {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            self.browser_settings.reported = None;
            return;
        }
        if !self.browser_supported() {
            return;
        }
        let call = browser_settings::report(self.device());
        if self.browser_settings.reported.as_ref() != Some(&call.payload) {
            self.browser_settings.reported = Some(call.payload.clone());
            self.call(call, |main, answer| {
                let Err(refusal) = answer else {
                    return;
                };
                if refusal.tag == NOT_REACHED {
                    main.browser_settings.reported = None;
                } else if refusal.tag != "EnvironmentAuthorizationError" {
                    // A session that may not operate is told nothing on every connection.
                    let title = "The server did not take the browser settings";
                    main.notify(Notice::error(title).text(refusal.text));
                }
            });
        }
    }
}
