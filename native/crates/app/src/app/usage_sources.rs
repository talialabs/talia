//! "Usage providers" on the providers page: the dialog that adds a hub or an endpoint, and the
//! question before one goes.
//!
//! The key that is typed is in a secure field of [`Form`] and goes from there into one
//! `server.updateSettings`, nowhere else. Nothing here that holds it is `Debug`.

use rune::TextEdit;
use talia_native_client::Call;
use talia_native_client::commits::refusal_words;
use talia_native_client::providers::{self, Reference};
use talia_native_client::settings::UPDATE;
use talia_native_client::usage_sources::{self as rules, Kind, Source};

use super::Main;
use super::notices::Notice;
use super::providers::{SourceAt, SourceDraft};

/// As the question before a provider goes.
const DOUBLE_CLICK: f64 = 0.4;

#[derive(Default)]
pub struct State {
    pub form: Option<Form>,
    pub removing: Option<Removing>,
}

pub struct Form {
    pub kind: Kind,
    pub url: TextEdit,
    /// Emptied when it is sent: the form goes with it.
    pub key: TextEdit,
    pub label: TextEdit,
    /// The secret provider the key is read from, if one was picked.
    pub source: SourceDraft,
    from: Option<Reference>,
}

pub struct Removing {
    pub id: String,
    pub label: String,
    shown: Option<f64>,
}

impl Form {
    /// The reference that is committed.
    #[must_use]
    pub fn reference(&self) -> Option<&Reference> {
        self.from.as_ref()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Url,
    Key,
    Path,
    Label,
}

impl Main {
    #[must_use]
    pub fn usage_sources(&self) -> Vec<Source> {
        rules::list(self.server_config().settings())
    }

    pub fn open_usage_source(&mut self, kind: Kind) {
        if self.providers_read_only() {
            return;
        }
        self.usage_sources.removing = None;
        // A select that was left open does not come back open.
        if self.open_source() == Some(SourceAt::UsageKey) {
            self.toggle_source(SourceAt::UsageKey);
        }
        self.usage_sources.form = Some(Form {
            kind,
            url: TextEdit::new(""),
            key: TextEdit::new("").secure(),
            label: TextEdit::new(""),
            source: SourceDraft::new(None),
            from: None,
        });
    }

    pub fn close_usage_source(&mut self) {
        self.usage_sources.form = None;
    }

    pub fn usage_source_mut(&mut self, field: Field) -> Option<&mut TextEdit> {
        let form = self.usage_sources.form.as_mut()?;
        Some(match field {
            Field::Url => &mut form.url,
            Field::Key => &mut form.key,
            Field::Path => &mut form.source.reference,
            Field::Label => &mut form.label,
        })
    }

    /// Whether the dialog's button may be pressed.
    #[must_use]
    pub fn can_add_usage_source(&self) -> bool {
        let Some(form) = &self.usage_sources.form else {
            return false;
        };
        let keyed = match form.source.provider(form.from.as_ref()) {
            None => !form.key.text.trim().is_empty(),
            // A provider that is picked holds the save until its path reads.
            Some(provider) => {
                let sources = providers::sources(self.server_config().value());
                let known = sources.iter().any(|one| one.id == provider);
                let path = &form.source.reference.text;
                if providers::parse(known, provider, path).is_none() {
                    return false;
                }
                true
            }
        };
        rules::can_add(form.kind, &form.url.text, keyed)
    }

    pub(super) fn usage_key_source(&mut self) -> Option<(&mut SourceDraft, Option<Reference>)> {
        let form = self.usage_sources.form.as_mut()?;
        Some((&mut form.source, form.from.clone()))
    }

    pub(super) fn set_usage_key_source(&mut self, from: Option<Reference>) {
        if let Some(form) = &mut self.usage_sources.form {
            form.from = from;
        }
    }

    /// Sends the source and closes the dialog; the typed key is gone with it.
    pub fn add_usage_source(&mut self) {
        if self.providers_read_only() {
            return;
        }
        // A path that is still being typed is taken as it stands.
        self.commit_reference(SourceAt::UsageKey);
        if !self.can_add_usage_source() {
            return;
        }
        let Some(form) = self.usage_sources.form.take() else {
            return;
        };
        let from = form.from.as_ref();
        let from = from.filter(|_| form.source.provider(from).is_some());
        let payload = rules::add(
            self.server_config().settings(),
            form.kind,
            &form.url.text,
            &form.label.text,
            &form.key.text,
            from,
        );
        self.change_usage_sources(payload);
    }

    fn change_usage_sources(&mut self, payload: serde_json::Value) {
        self.settings_trying();
        // The payload may hold a typed key: it is not printed.
        self.call(
            Call::change(UPDATE, payload).private(),
            |main, answer| match answer {
                Ok(saved) => main.settings_saved(saved),
                Err(refusal) => {
                    let why = refusal_words(&refusal);
                    main.notify(Notice::error("Setting not saved").text(why));
                }
            },
        );
    }

    pub fn ask_remove_usage_source(&mut self, id: &str) {
        if self.providers_read_only() {
            return;
        }
        let one = self.usage_sources().into_iter().find(|one| one.id == id);
        self.usage_sources.removing = one.map(|one| Removing {
            id: one.id,
            label: one.label,
            shown: None,
        });
    }

    #[must_use]
    pub fn asking_usage_source(&self) -> Option<&Removing> {
        self.usage_sources.removing.as_ref()
    }

    #[must_use]
    pub fn adding_usage_source(&self) -> Option<&Form> {
        self.usage_sources.form.as_ref()
    }

    pub fn usage_source_question_shown(&mut self, clock: f64) {
        if let Some(asking) = &mut self.usage_sources.removing {
            asking.shown = Some(clock);
        }
    }

    pub fn keep_usage_source(&mut self) {
        self.usage_sources.removing = None;
    }

    pub fn remove_usage_source(&mut self, clock: f64, double_click: f64) {
        if self.providers_read_only() {
            return;
        }
        let shown = self
            .usage_sources
            .removing
            .as_ref()
            .and_then(|one| one.shown);
        if !shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK)) {
            return;
        }
        if let Some(asking) = self.usage_sources.removing.take() {
            self.change_usage_sources(rules::remove(&asking.id));
        }
    }

    /// Lets go of what is open when the providers page is left.
    pub(super) fn leave_usage_sources(&mut self) {
        self.usage_sources = State::default();
    }
}
