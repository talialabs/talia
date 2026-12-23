//! Settings, Devices: Expo (EAS) and Simlock hosts and their keys.
//!
//! A typed key lives only in the dialog's masked field. It goes out in calls marked private, is
//! dropped with the dialog, and no refusal that repeats it is shown.

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Refusal;
use talia_native_client::device_settings as hosts;
use talia_native_client::device_settings_clouds::{self as clouds, Account, Kind};
use talia_native_client::providers::Reference;

use super::Main;
use super::device_settings::{MAYBE_DONE, title_of, unknown};
use super::providers::{SourceAt, SourceDraft};

/// How the check of a key went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyCheck {
    Pending,
    SignedIn(Account),
    Accepted(String),
    Failed(String),
}

/// What a check asked about: it holds only while the form still says this.
#[derive(Clone, PartialEq, Eq)]
struct Asked {
    key: Value,
    url: String,
}

/// The dialog that adds or edits an Expo or Simlock host.
pub struct CloudEditor {
    number: u64,
    pub kind: Kind,
    /// The host as it was when the dialog opened; none for a new one.
    pub edited: Option<Value>,
    id: String,
    pub label: TextEdit,
    pub url: TextEdit,
    /// The Expo project.
    pub app: Option<String>,
    pub choosing_app: bool,
    pub numbers: Vec<TextEdit>,
    /// A key typed here.
    pub key: TextEdit,
    pub source: SourceDraft,
    pub from: Option<Reference>,
    /// The saved key is not kept.
    cleared: bool,
    check: Option<(Asked, KeyCheck)>,
    pub saving: bool,
}

fn typed_key() -> TextEdit {
    TextEdit::new("").secure()
}

impl CloudEditor {
    /// The saved key that is still kept: the server's marker for it.
    #[must_use]
    pub fn kept(&self) -> Option<&Value> {
        let saved = &self.edited.as_ref()?[self.kind.key_field()];
        (!self.cleared && saved.is_string() && clouds::has_key(saved)).then_some(saved)
    }

    /// Whether `key` is the one the host had when the dialog opened, marker or reference.
    #[must_use]
    pub fn unchanged(&self, key: &Value) -> bool {
        let saved = self
            .edited
            .as_ref()
            .map(|host| &host[self.kind.key_field()]);
        !self.cleared && clouds::has_key(key) && saved == Some(key)
    }

    /// Whether there is a key that "Clear" would take away.
    #[must_use]
    pub fn has_key(&self) -> bool {
        self.kept().is_some() || self.from.is_some() || !self.key.text.is_empty()
    }

    /// The key a save would send.
    fn key_value(&self) -> Value {
        if let Some(from) = &self.from {
            return from.value();
        }
        let typed = self.key.text.trim();
        if !typed.is_empty() {
            return typed.into();
        }
        self.kept().cloned().unwrap_or_else(|| "".into())
    }

    fn asked(&self) -> Asked {
        Asked {
            key: self.key_value(),
            url: self.url.text.trim().to_owned(),
        }
    }

    /// The check of what the form says now.
    #[must_use]
    pub fn check(&self) -> Option<&KeyCheck> {
        let (asked, check) = self.check.as_ref()?;
        (*asked == self.asked()).then_some(check)
    }

    /// A provider is picked, or a path typed, that does not yet make a key.
    #[must_use]
    pub fn path_missing(&self) -> bool {
        self.source.picked.is_some() || self.source.invalid
    }

    /// A path is typed for a picked provider and not yet taken: "Save" and "Check" take it.
    #[must_use]
    pub fn path_waits(&self) -> bool {
        let source = &self.source;
        source.picked.is_some() && !source.invalid && !source.reference.text.trim().is_empty()
    }

    /// The host that the form says, or why it cannot be saved.
    pub fn host(&self) -> Result<Value, &'static str> {
        if self.path_missing() {
            return Err("Enter a valid secret reference.");
        }
        let draft = clouds::Draft {
            id: &self.id,
            label: &self.label.text,
            app: self.app.as_deref(),
            url: &self.url.text,
            key: self.key_value(),
            numbers: self.numbers.iter().map(|one| one.text.as_str()).collect(),
        };
        clouds::written(self.kind, &draft)
    }

    /// What must not be shown if the server repeats it.
    fn secrets(&self) -> Vec<String> {
        let typed = self.key.text.trim();
        (!typed.is_empty())
            .then(|| typed.to_owned())
            .into_iter()
            .collect()
    }
}

fn repeated(words: &str, secrets: &[String]) -> bool {
    secrets.iter().any(|one| clouds::repeats(words, one))
}

/// The words of a refused change. Words that repeat the key are not shown.
fn words_of(refusal: &Refusal, secrets: &[String]) -> String {
    let words = talia_native_client::commits::refusal_words(refusal);
    if repeated(&words, secrets) {
        "The settings update failed.".to_owned()
    } else {
        words
    }
}

/// The words of a refused check.
fn check_words(refusal: &Refusal, secrets: &[String]) -> String {
    let words = talia_native_client::commits::refusal_words(refusal);
    if repeated(&words, secrets) {
        "The key was refused.".to_owned()
    } else {
        words
    }
}

impl Main {
    #[must_use]
    pub fn cloud_hosts(&self, kind: Kind) -> Vec<Value> {
        clouds::listed(self.server_config().settings(), kind)
    }

    /// Whether the server takes hosts of this kind and, for Simlock, the settings offer them.
    #[must_use]
    pub fn offers_cloud(&self, kind: Kind) -> bool {
        let service = self.devices.service.as_ref();
        service.is_some_and(|service| match kind {
            Kind::Eas => service.offers.eas_hosts,
            Kind::Simlock => {
                service.offers.simlock_hosts
                    && self.server_config().settings()[clouds::SIMLOCK_ON] == true
            }
        })
    }

    #[must_use]
    pub fn cloud_editor(&self) -> Option<&CloudEditor> {
        self.device_settings.cloud.as_ref()
    }

    pub fn cloud_editor_mut(&mut self) -> Option<&mut CloudEditor> {
        self.device_settings.cloud.as_mut()
    }

    fn may_edit_clouds(&self, kind: Kind) -> bool {
        self.changes_devices() && self.device_lock(kind.setting()).is_none()
    }

    /// Opens the dialog for a new host, or for the one with this id.
    pub fn edit_cloud_host(&mut self, kind: Kind, id: Option<&str>) {
        if !self.may_edit_clouds(kind) || self.device_editor().is_some() {
            return;
        }
        let edited = id.and_then(|id| {
            let listed = self.cloud_hosts(kind).into_iter();
            listed.into_iter().find(|one| one["id"] == id)
        });
        if id.is_some() && edited.is_none() {
            return;
        }
        let id = match id {
            Some(id) => id.to_owned(),
            None => hosts::host_id(&self.new_id("host")).to_owned(),
        };
        let field = |words: &str| {
            let mut edit = TextEdit::default();
            edit.replace_text(words);
            edit
        };
        let of = edited.as_ref();
        let text = |key: &str| of.and_then(|host| host[key].as_str());
        let saved = of.map(|host| &host[kind.key_field()]);
        let from = saved.filter(|key| key.is_object()).map(|key| Reference {
            provider: key["provider"].as_str().unwrap_or_default().to_owned(),
            reference: key["reference"].as_str().unwrap_or_default().to_owned(),
        });
        let numbers = kind.limits().iter().map(|limit| {
            let number = of.map_or(limit.usual, |host| clouds::number(host, limit));
            field(&number.to_string())
        });
        self.device_settings.opened += 1;
        self.device_settings.cloud = Some(CloudEditor {
            number: self.device_settings.opened,
            kind,
            label: field(text("label").unwrap_or_else(|| kind.new_label())),
            url: field(text("gatewayUrl").unwrap_or_default()),
            app: text("appId").map(str::to_owned),
            choosing_app: false,
            numbers: numbers.collect(),
            key: typed_key(),
            source: SourceDraft::new(from.as_ref()),
            from,
            cleared: false,
            check: None,
            saving: false,
            edited,
            id,
        });
    }

    pub fn close_cloud_editor(&mut self) {
        if self.cloud_editor().is_some_and(|editor| !editor.saving) {
            self.drop_cloud_editor();
        }
    }

    /// The dialog goes, and with it what was typed.
    pub(crate) fn drop_cloud_editor(&mut self) {
        if self.open_source() == Some(SourceAt::Device) {
            self.toggle_source(SourceAt::Device);
        }
        self.device_settings.cloud = None;
    }

    /// Takes the saved key, the typed one and the reference away.
    pub fn clear_cloud_key(&mut self) {
        if let Some(editor) = self.cloud_editor_mut().filter(|one| !one.saving) {
            editor.cleared = true;
            editor.key = typed_key();
            editor.from = None;
            editor.source = SourceDraft::new(None);
        }
    }

    pub fn choose_cloud_app(&mut self, app: Option<String>) {
        if let Some(editor) = self.cloud_editor_mut() {
            editor.app = app;
            editor.choosing_app = false;
        }
    }

    pub fn show_cloud_apps(&mut self, shown: bool) {
        if let Some(editor) = self.cloud_editor_mut() {
            editor.choosing_app = shown;
        }
    }

    pub(super) fn device_source(&mut self) -> Option<(&mut SourceDraft, Option<Reference>)> {
        let editor = self.device_settings.cloud.as_mut()?;
        Some((&mut editor.source, editor.from.clone()))
    }

    pub(super) fn set_device_source(&mut self, from: Option<Reference>) {
        if let Some(editor) = self.cloud_editor_mut() {
            editor.from = from;
        }
    }

    pub(super) fn clear_device_key(&mut self) {
        if let Some(editor) = self.cloud_editor_mut() {
            editor.key = typed_key();
        }
    }

    /// Has the server try the key that the form says.
    pub fn check_cloud_key(&mut self) {
        self.commit_reference(SourceAt::Device);
        if !self.changes_devices() {
            return;
        }
        let Some(editor) = self.cloud_editor() else {
            return;
        };
        if editor.path_missing() || editor.check() == Some(&KeyCheck::Pending) {
            return;
        }
        let asked = editor.asked();
        // The saved key stays on the server: it is asked for by the host's id.
        let saved = editor.unchanged(&asked.key);
        let id = saved.then(|| editor.id.clone());
        let key = (!saved).then(|| asked.key.clone());
        let call = match editor.kind {
            Kind::Eas => clouds::account(id.as_deref(), key.as_ref()),
            Kind::Simlock => {
                if !clouds::is_origin(&asked.url) {
                    return;
                }
                let key = key.filter(clouds::has_key);
                clouds::identity(&asked.url, id.as_deref(), key.as_ref())
            }
        };
        let (number, kind, secrets) = (editor.number, editor.kind, editor.secrets());
        if let Some(editor) = self.cloud_editor_mut() {
            editor.check = Some((asked.clone(), KeyCheck::Pending));
        }
        self.call(call, move |main, answer| {
            let editor = main.cloud_editor_mut();
            let Some(editor) = editor.filter(|editor| editor.number == number) else {
                return;
            };
            let check = match answer {
                Ok(answer) if kind == Kind::Eas => KeyCheck::SignedIn(clouds::signed_in(&answer)),
                Ok(answer) => KeyCheck::Accepted(clouds::accepted(&answer)),
                Err(refusal) if unknown(&refusal) => KeyCheck::Failed("No answer came.".to_owned()),
                Err(refusal) => KeyCheck::Failed(check_words(&refusal, &secrets)),
            };
            // A later check, of what was typed since, is not overwritten.
            if editor.check.as_ref().is_some_and(|(of, _)| *of == asked) {
                editor.check = Some((asked, check));
            }
        });
    }

    /// Whether another client or an agent took the edited host away.
    #[must_use]
    pub fn cloud_editor_gone(&self) -> bool {
        self.cloud_editor().is_some_and(|editor| {
            editor.edited.is_some()
                && !(self.cloud_hosts(editor.kind).iter())
                    .any(|one| one["id"] == editor.id.as_str())
        })
    }

    /// Whether saving would remove the saved token: the server keeps it only for the gateway it
    /// was saved for.
    #[must_use]
    pub fn cloud_token_moves(&self) -> bool {
        self.cloud_editor().is_some_and(|editor| {
            let listed = self.cloud_hosts(editor.kind).into_iter();
            let listed = { listed }.find(|one| one["id"] == editor.id.as_str());
            editor.kind == Kind::Simlock
                && editor.unchanged(&editor.key_value())
                && listed.is_some_and(|host| {
                    let saved = host["gatewayUrl"].as_str().unwrap_or_default();
                    !clouds::same_gateway(saved, &editor.url.text)
                })
        })
    }

    #[must_use]
    pub fn can_save_cloud_host(&self) -> bool {
        self.cloud_editor().is_some_and(|editor| {
            self.may_edit_clouds(editor.kind) && !self.device_settings.writing && !editor.saving
        }) && !self.cloud_editor_gone()
            && self.cloud_editor().is_some_and(|one| one.host().is_ok())
    }

    /// Saves what the form says.
    pub fn save_cloud_host(&mut self) {
        self.commit_reference(SourceAt::Device);
        if !self.can_save_cloud_host() {
            return;
        }
        let Some(editor) = self.cloud_editor() else {
            return;
        };
        let Ok(host) = editor.host() else { return };
        let (kind, number, secrets) = (editor.kind, editor.number, editor.secrets());
        // Nothing typed and nothing cleared: the key the list holds now stays.
        let keep = editor.unchanged(&host[kind.key_field()]);
        let next = clouds::changed(&self.cloud_hosts(kind), kind, &host, keep);
        let label = host["label"].as_str().unwrap_or_default();
        let label = label.to_owned();
        if let Some(editor) = self.cloud_editor_mut() {
            editor.saving = true;
        }
        self.write_cloud(kind, next, Some(number), (label, "saved"), secrets);
    }

    /// Asks whether this host is to be removed.
    pub fn ask_remove_cloud_host(&mut self, kind: Kind, id: &str) {
        if self.may_edit_clouds(kind) && !self.device_settings.writing {
            self.device_settings.removing_cloud = Some((kind, id.to_owned()));
        }
    }

    /// The host whose removal is asked about, while it is still there.
    #[must_use]
    pub fn removing_cloud_host(&self) -> Option<(Kind, Value)> {
        let (kind, id) = self.device_settings.removing_cloud.as_ref()?;
        let listed = self.cloud_hosts(*kind).into_iter();
        let host = { listed }.find(|one| one["id"] == id.as_str())?;
        Some((*kind, host))
    }

    pub fn keep_cloud_host(&mut self) {
        self.device_settings.removing_cloud = None;
    }

    /// Removes the host that was asked about.
    pub fn remove_cloud_host(&mut self) {
        let found = self.removing_cloud_host();
        self.device_settings.removing_cloud = None;
        let Some((kind, host)) = found else { return };
        if !self.may_edit_clouds(kind) || self.device_settings.writing {
            return;
        }
        let id = host["id"].as_str().unwrap_or_default();
        let label = host["label"].as_str().unwrap_or_default().to_owned();
        let next = clouds::removed(&self.cloud_hosts(kind), id);
        self.write_cloud(kind, next, None, (label, "removed"), Vec::new());
    }

    fn write_cloud(
        &mut self,
        kind: Kind,
        list: Vec<Value>,
        editor: Option<u64>,
        (label, done): (String, &'static str),
        secrets: Vec<String>,
    ) {
        self.device_settings.writing = true;
        self.call(clouds::save(kind, list), move |main, answer| {
            main.device_settings.writing = false;
            let open = main.cloud_editor_mut();
            let open = open.filter(|open| Some(open.number) == editor);
            match answer {
                Ok(settings) => {
                    if open.is_some() {
                        main.drop_cloud_editor();
                    }
                    main.settings_saved(settings);
                }
                Err(refusal) => {
                    if let Some(open) = open {
                        open.saving = false;
                    }
                    let words = if unknown(&refusal) {
                        MAYBE_DONE.to_owned()
                    } else {
                        words_of(&refusal, &secrets)
                    };
                    let failed = format!("{label} was not {done}");
                    main.say_refused(title_of(&refusal, failed, &label), words);
                }
            }
        });
    }
}
