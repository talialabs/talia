//! A Codex that the server installs and runs: the followed install, installing before signing in,
//! changing the way of having Codex, and adding another ChatGPT account.

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::client;
use talia_native_client::codex_setup::{self, Install};
use talia_native_client::commits::refusal_words;
use talia_native_client::settings::UPDATE;
use talia_native_client::sign_in::Subject;
use talia_native_client::{Call, Follow, News, Refusal, providers};

use super::Main;
use super::settings::Page;

/// A sign-in that waits for its install.
#[derive(Debug)]
struct Then {
    instance: String,
    way: &'static str,
    /// What the server answered to the start; none until it has.
    started: Option<Install>,
}

/// The dialog that adds another ChatGPT account.
#[derive(Debug)]
pub struct NewAccount {
    pub name: TextEdit,
    /// The instance, once it was asked for.
    pub instance: Option<String>,
    /// The entry is on its way.
    pub pending: bool,
    /// Why the account was not added.
    pub error: Option<String>,
    /// Its sign-in is still to be begun.
    start: bool,
    /// Its sign-in was begun: the dialog goes with it.
    signing: bool,
}

#[derive(Default)]
pub struct State {
    /// The instance whose install is followed, and the stream's number.
    following: Option<(String, u64)>,
    install: Option<Install>,
    /// The stream was refused.
    lost: bool,
    /// A start or a cancel is under way.
    pending: bool,
    error: Option<String>,
    then: Option<Then>,
    account: Option<NewAccount>,
}

impl Main {
    /// Whether the instance is a Codex the server runs itself, as it is set up to be.
    #[must_use]
    pub fn codex_is_managed(&self, id: &str) -> bool {
        codex_setup::is_managed(&self.provider_entry(id, "codex"))
    }

    fn codex_new_instance(&self) -> Option<&str> {
        self.codex_setup.account.as_ref()?.instance.as_deref()
    }

    /// The instance a sign-in is followed for on behalf of the new account.
    pub(super) fn codex_account_instance(&self) -> Option<String> {
        self.codex_new_instance().map(str::to_owned)
    }

    /// Follows the install of the managed Codex the window shows, if it shows one.
    pub(super) fn sync_codex_setup(&mut self) {
        if self.settings_page() != Some(Page::Providers) {
            self.codex_setup.account = None;
        }
        let wanted = self.codex_account_instance().or_else(|| {
            (self.settings_page() == Some(Page::Providers))
                .then(|| self.picked_provider())
                .flatten()
                .filter(|id| {
                    self.sign_in_subject(id)
                        .is_some_and(|one| one.driver == "codex")
                })
                .filter(|id| self.codex_is_managed(id))
        });
        let followed = self.codex_setup.following.as_ref().map(|(id, _)| id);
        if wanted.as_ref() != followed {
            if let Some((_, number)) = self.codex_setup.following.take() {
                self.unfollow(number);
            }
            self.codex_setup.install = None;
            self.codex_setup.lost = false;
            self.codex_setup.error = None;
            self.codex_setup.then = None;
            if let Some(id) = wanted {
                let follow =
                    Follow::always(codex_setup::SUBSCRIBE, json!({"instanceId": id.as_str()}));
                let heard = id.clone();
                let number = self.follow(follow, move |main, news| main.codex_news(&heard, news));
                self.codex_setup.following = Some((id, number));
            }
        }
        self.codex_go_on();
        self.sync_provider_setup();
    }

    fn codex_follows(&self, id: &str) -> bool {
        self.codex_setup
            .following
            .as_ref()
            .is_some_and(|(followed, _)| followed == id)
    }

    fn codex_news(&mut self, id: &str, news: News) {
        if !self.codex_follows(id) {
            return;
        }
        match news {
            News::Again => {
                self.codex_setup.install = None;
                self.codex_setup.lost = false;
            }
            News::Values(states) => {
                if let Some(state) = states.last() {
                    self.codex_setup.install = Some(Install::read(state));
                }
            }
            News::Ended(refusal) => self.codex_setup.lost = refusal.is_some(),
        }
        self.codex_go_on();
    }

    /// Does what waited for something that has arrived.
    pub(super) fn codex_go_on(&mut self) {
        self.codex_sign_in_after_install();
        self.codex_new_account_goes_on();
    }

    fn codex_sign_in_after_install(&mut self) {
        let Some(then) = &self.codex_setup.then else {
            return;
        };
        let Some(started) = &then.started else {
            return;
        };
        let current = self.codex_setup.install.as_ref();
        let Some(ready) = codex_setup::settle(started, current) else {
            return;
        };
        // A sign-in can start once its state was heard.
        if ready && self.auth(&then.instance).is_none() {
            return;
        }
        if let Some(then) = self.codex_setup.then.take()
            && ready
        {
            self.sign_in_with(&then.instance, then.way);
        }
    }

    fn codex_new_account_goes_on(&mut self) {
        let Some(account) = &self.codex_setup.account else {
            return;
        };
        let Some(id) = account.instance.clone() else {
            return;
        };
        let provider = provider(self.server_config().value(), &id);
        if codex_setup::connected(&provider) {
            self.close_codex_account();
            return;
        }
        // The sign-in was put away: so is the account's dialog, the account stays in the list.
        if account.signing && self.sign_in_dialog().is_none() {
            self.close_codex_account();
            return;
        }
        let ready = account.start
            && provider["setup"]["canInstall"] == true
            && self.codex_setup.install.is_some()
            && self.auth(&id).is_some();
        if ready {
            if let Some(account) = &mut self.codex_setup.account {
                account.start = false;
            }
            self.connect_chatgpt(&id, talia_native_client::sign_in::CHATGPT);
        }
        if self.sign_in_dialog().is_some()
            && let Some(account) = &mut self.codex_setup.account
        {
            account.signing = true;
        }
    }

    /// The followed install of this instance.
    #[must_use]
    pub fn codex_install(&self, id: &str) -> Option<&Install> {
        self.codex_setup
            .install
            .as_ref()
            .filter(|_| self.codex_follows(id))
    }

    /// The install's state, for scenes and tests.
    pub fn hear_codex_install(&mut self, state: &Value) {
        self.codex_setup.install = Some(Install::read(state));
    }

    /// Whether the server can install Codex for this instance.
    #[must_use]
    pub fn codex_can_install(&self, id: &str) -> bool {
        provider(self.server_config().value(), id)["setup"]["canInstall"] == true
    }

    /// The home the instance's Codex shares, and its own shadow home where it has one.
    #[must_use]
    pub fn codex_paths(&self, id: &str) -> Option<(String, Option<String>)> {
        let paths = &provider(self.server_config().value(), id)["runtimePaths"];
        let home = paths["homePath"].as_str()?.to_owned();
        Some((home, paths["shadowHomePath"].as_str().map(str::to_owned)))
    }

    /// A start or a cancel is under way, or a sign-in waits for its install to start.
    #[must_use]
    pub fn codex_setup_pending(&self) -> bool {
        self.codex_setup.pending
    }

    #[must_use]
    pub fn codex_setup_problem(&self) -> Option<&str> {
        let state = &self.codex_setup;
        let failed = || {
            let install = state.install.as_ref()?;
            install
                .message
                .as_deref()
                .filter(|_| install.phase == "failed")
        };
        state
            .error
            .as_deref()
            .or_else(failed)
            .or_else(|| state.lost.then_some(codex_setup::UNREAD))
    }

    /// Signs in to ChatGPT, after installing Codex or bringing it up to date where that is needed.
    pub fn connect_chatgpt(&mut self, id: &str, way: &'static str) {
        let needed =
            self.codex_is_managed(id) && self.codex_install(id).is_some_and(Install::needed);
        if needed {
            self.install_codex(id, Some(way));
        } else {
            self.sign_in_with(id, way);
        }
    }

    /// Starts an install, and the sign-in of `then` once it has ended well.
    pub fn install_codex(&mut self, id: &str, then: Option<&'static str>) {
        if self.codex_setup.pending || !self.codex_follows(id) {
            return;
        }
        self.codex_setup.pending = true;
        self.codex_setup.error = None;
        self.codex_setup.then = then.map(|way| Then {
            instance: id.to_owned(),
            way,
            started: None,
        });
        let call = Call::change(codex_setup::START, json!({"instanceId": id}));
        let id = id.to_owned();
        self.call(call, move |main, answer| main.codex_answered(&id, answer));
    }

    fn codex_answered(&mut self, id: &str, answer: Result<Value, Refusal>) {
        self.codex_setup.pending = false;
        if !self.codex_follows(id) {
            return;
        }
        match answer {
            Ok(state) => {
                let state = Install::read(&state);
                if let Some(then) = &mut self.codex_setup.then {
                    then.started = Some(state.clone());
                }
                // The stream may already have said how the install that is answered here ended.
                let behind = state.active()
                    && self.codex_setup.install.as_ref().is_some_and(|install| {
                        install.operation == state.operation && !install.active()
                    });
                if !behind {
                    self.codex_setup.install = Some(state);
                }
                self.codex_go_on();
            }
            Err(refusal) => {
                self.codex_setup.then = None;
                let words = refusal_words(&refusal);
                self.codex_setup.error = Some(if words.is_empty() {
                    codex_setup::FAILED.to_owned()
                } else {
                    words
                });
            }
        }
    }

    pub fn cancel_codex_install(&mut self, id: &str) {
        let operation = self
            .codex_install(id)
            .filter(|install| install.active())
            .and_then(|install| install.operation.clone());
        let Some(operation) = operation else { return };
        if self.codex_setup.pending {
            return;
        }
        self.codex_setup.pending = true;
        self.codex_setup.error = None;
        // Nothing follows a cancelled install.
        self.codex_setup.then = None;
        let payload = json!({"instanceId": id, "operationId": operation});
        let call = Call::change(codex_setup::CANCEL, payload);
        let id = id.to_owned();
        self.call(call, move |main, answer| main.codex_answered(&id, answer));
    }

    /// Makes the instance use the Codex the server runs, or the one that is there.
    pub fn set_codex_mode(&mut self, id: &str, managed: bool) {
        let entry = codex_setup::with_mode(&self.provider_entry(id, "codex"), managed);
        self.save_provider(id, entry);
        self.sync_sign_in();
        self.sync_codex_setup();
    }

    #[must_use]
    pub fn codex_account(&self) -> Option<&NewAccount> {
        self.codex_setup.account.as_ref()
    }

    pub fn codex_account_name_mut(&mut self) -> Option<&mut TextEdit> {
        self.codex_setup.account.as_mut().map(|one| &mut one.name)
    }

    /// Opens the dialog that adds a ChatGPT account, in place of the wizard.
    pub fn open_codex_account(&mut self) {
        self.close_add_provider();
        self.codex_setup.account = Some(NewAccount {
            name: TextEdit::new("Personal"),
            instance: None,
            pending: false,
            error: None,
            start: true,
            signing: false,
        });
    }

    pub fn close_codex_account(&mut self) {
        if self.codex_setup.account.take().is_some() {
            self.sync_sign_in();
            self.sync_codex_setup();
        }
    }

    pub fn create_codex_account(&mut self) {
        let Some(account) = &mut self.codex_setup.account else {
            return;
        };
        let typed = account.name.text.trim().to_owned();
        if account.pending || account.instance.is_some() || typed.is_empty() {
            return;
        }
        account.pending = true;
        account.error = None;
        // The web app's `codex_<uuid>`; only its being new matters.
        let id = client::new_id("codex").replace(':', "_");
        let call = Call::change(
            UPDATE,
            providers::create(&id, codex_setup::account_entry(&typed)),
        )
        .private();
        self.call(call, move |main, answer| {
            main.codex_account_saved(&id, answer)
        });
    }

    fn codex_account_saved(&mut self, id: &str, answer: Result<Value, Refusal>) {
        let waiting = self.codex_setup.account.as_mut();
        let waiting = waiting.filter(|one| one.pending);
        match answer {
            Ok(saved) => {
                if let Some(account) = waiting {
                    account.pending = false;
                    account.instance = Some(id.to_owned());
                }
                self.settings_saved(saved);
                self.show_provider(id);
            }
            Err(refusal) => {
                if let Some(account) = waiting {
                    account.pending = false;
                    account.error = Some(refusal_words(&refusal));
                }
            }
        }
        self.sync_sign_in();
        self.sync_codex_setup();
    }
}

/// The server's snapshot of one instance; null where it says nothing of it.
fn provider(config: &Value, id: &str) -> Value {
    config["providers"]
        .as_array()
        .and_then(|all| all.iter().find(|one| one["instanceId"] == id))
        .cloned()
        .unwrap_or_default()
}

/// Whether the card of this instance is that of a ChatGPT account.
#[must_use]
pub fn is_chatgpt(main: &Main, subject: &Subject) -> bool {
    subject.driver == "codex" && main.codex_is_managed(&subject.instance)
}
