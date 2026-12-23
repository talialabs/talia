//! Installing a provider on the server's machine, on its page: the followed install, starting
//! and cancelling it, and taking Antigravity's downloaded runtime away. A Codex the server runs
//! itself is `codex_setup`'s.

use serde_json::{Value, json};
use talia_native_client::codex_setup::{self, Install};
use talia_native_client::commits::refusal_words;
use talia_native_client::provider_setup::{self, Facts};
use talia_native_client::settings::providers as configured;
use talia_native_client::{Call, Follow, News, Refusal, providers};

use super::Main;
use super::settings::Page;

#[derive(Default)]
pub struct State {
    /// The instance whose install is followed, and the stream's number.
    following: Option<(String, u64)>,
    install: Option<Install>,
    /// The stream was refused.
    lost: bool,
    /// A start, a cancel or a removal is under way.
    pending: bool,
    error: Option<String>,
}

/// The "Runtime" row of one instance, as it is to be drawn.
pub struct Row {
    pub description: String,
    pub install: Option<Install>,
    pub name: String,
    /// The words of the button that installs, where there is one.
    pub offers: Option<String>,
    /// The operation that can be cancelled.
    pub cancels: Option<String>,
    /// The downloaded runtime can be taken away.
    pub removes: bool,
    /// Its buttons wait.
    pub held: bool,
    pub problem: Option<String>,
    /// The problem is that the state cannot be read: it can be asked for again.
    pub unread: bool,
    /// Antigravity is off: it is turned on first.
    pub off: bool,
}

impl Main {
    /// The driver of an instance whose page has this row.
    fn installable(&self, id: &str) -> Option<String> {
        let all = configured(self.server_config());
        let one = all.into_iter().find(|one| one.instance == id)?;
        let offered = match one.driver.as_str() {
            "antigravity" => true,
            "codex" if self.codex_is_managed(id) => false,
            _ => self.snapshot(id)["setup"]["canInstall"] == true,
        };
        offered.then_some(one.driver)
    }

    /// The server's snapshot of one instance; null where it says nothing of it.
    fn snapshot(&self, id: &str) -> &Value {
        let all = self.server_config().value()["providers"].as_array();
        all.and_then(|all| all.iter().find(|one| one["instanceId"] == id))
            .unwrap_or(&Value::Null)
    }

    /// Follows the install of the provider the window shows, if it can have one.
    pub(super) fn sync_provider_setup(&mut self) {
        let wanted = (self.settings_page() == Some(Page::Providers))
            .then(|| self.picked_provider())
            .flatten()
            .filter(|id| self.installable(id).is_some());
        let followed = self.provider_setup.following.as_ref().map(|(id, _)| id);
        if wanted.as_ref() == followed {
            return;
        }
        if let Some((_, number)) = self.provider_setup.following.take() {
            self.unfollow(number);
        }
        self.provider_setup = State::default();
        if let Some(id) = wanted {
            self.follow_install(id);
        }
    }

    fn follow_install(&mut self, id: String) {
        let follow = Follow::always(codex_setup::SUBSCRIBE, json!({"instanceId": id.as_str()}));
        let heard = id.clone();
        let number = self.follow(follow, move |main, news| main.install_news(&heard, news));
        self.provider_setup.following = Some((id, number));
    }

    fn install_followed(&self, id: &str) -> bool {
        self.provider_setup
            .following
            .as_ref()
            .is_some_and(|(followed, _)| followed == id)
    }

    fn install_news(&mut self, id: &str, news: News) {
        if !self.install_followed(id) {
            return;
        }
        let state = &mut self.provider_setup;
        match news {
            News::Again => {
                state.install = None;
                state.lost = false;
            }
            News::Values(states) => {
                if let Some(value) = states.last() {
                    state.install = Some(Install::read(value));
                }
            }
            News::Ended(refusal) => state.lost = refusal.is_some(),
        }
    }

    /// The install's state, for scenes and tests.
    pub fn hear_provider_install(&mut self, value: &Value) {
        self.provider_setup.install = Some(Install::read(value));
    }

    /// Asks for the state again after it was refused.
    pub fn retry_provider_setup(&mut self) {
        if let Some((_, number)) = self.provider_setup.following.take() {
            self.unfollow(number);
        }
        self.sync_provider_setup();
    }

    #[must_use]
    pub fn provider_setup_row(&self, id: &str) -> Option<Row> {
        let driver = self.installable(id)?;
        let entry = self.provider_entry(id, &driver);
        let provider = self.snapshot(id);
        let managed = driver == "antigravity";
        let place = self.server_label();
        let name = providers::driver(&driver).map_or(driver.as_str(), |one| one.label);
        let custom = managed
            && entry
                .get("config")
                .and_then(|config| config["binaryPath"].as_str())
                .is_some_and(|path| !path.trim().is_empty());
        let facts = Facts {
            installed: provider["installed"] == true,
            can_install: provider["setup"]["canInstall"] == true,
            enabled: entry.get("enabled") != Some(&Value::Bool(false)),
            managed,
            driver: &driver,
            name,
            place: &place,
            custom,
        };
        let state = &self.provider_setup;
        let followed = self.install_followed(id);
        let install = state.install.as_ref().filter(|_| followed);
        let signing_in = self.auth(id).is_some_and(|auth| auth.active());
        let lost = followed && state.lost;
        let held = state.pending || lost || !followed;
        let active = install.filter(|one| one.active());
        let offers = facts
            .offers_install(install)
            .then(|| facts.install_words(install));
        let removes = offers.is_some() && install.is_some_and(|one| one.can_remove);
        let problem = state
            .error
            .clone()
            .or_else(|| lost.then(|| provider_setup::UNREAD.to_owned()));
        Some(Row {
            description: facts.description(install),
            cancels: active.and_then(|one| one.operation.clone()),
            install: install.cloned(),
            name: name.to_owned(),
            offers,
            removes,
            held: held || (signing_in && active.is_none()),
            unread: lost && state.error.is_none(),
            problem,
            off: managed && !facts.enabled,
        })
    }

    /// One call of the install, if none is under way.
    fn install_call(&mut self, id: &str, method: &'static str, payload: Value) {
        if self.provider_setup.pending || !self.install_followed(id) {
            return;
        }
        self.provider_setup.pending = true;
        self.provider_setup.error = None;
        let id = id.to_owned();
        self.call(Call::change(method, payload), move |main, answer| {
            main.install_answered(&id, answer);
        });
    }

    fn install_answered(&mut self, id: &str, answer: Result<Value, Refusal>) {
        if !self.install_followed(id) {
            return;
        }
        let state = &mut self.provider_setup;
        state.pending = false;
        match answer {
            Ok(value) => {
                let answered = Install::read(&value);
                // The stream may already have said how the install that is answered here ended.
                let behind = answered.active()
                    && state.install.as_ref().is_some_and(|install| {
                        install.operation == answered.operation && !install.active()
                    });
                if !behind {
                    state.install = Some(answered);
                }
            }
            Err(refusal) => {
                let words = refusal_words(&refusal);
                state.error = Some(if words.is_empty() {
                    provider_setup::FAILED.to_owned()
                } else {
                    words
                });
            }
        }
    }

    pub fn start_provider_install(&mut self, id: &str) {
        self.install_call(id, codex_setup::START, json!({"instanceId": id}));
    }

    pub fn cancel_provider_install(&mut self, id: &str, operation: &str) {
        let payload = json!({"instanceId": id, "operationId": operation});
        self.install_call(id, codex_setup::CANCEL, payload);
    }

    /// Takes the downloaded runtime away, once the question was answered.
    pub(super) fn remove_provider_runtime(&mut self, id: &str) {
        self.install_call(id, provider_setup::REMOVE, json!({"instanceId": id}));
    }

    /// Turns the instance on, so that it can be installed and signed in to.
    pub fn enable_provider(&mut self, id: &str, driver: &str) {
        let mut entry = self.provider_entry(id, driver);
        entry.insert("enabled".to_owned(), true.into());
        self.save_provider(id, entry);
        self.sync_provider_setup();
    }
}
