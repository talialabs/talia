//! Signing a provider in again: which attempt is followed, what is open, what is being typed.
//!
//! The pasted code and the fields' values live only in the fields until they are sent, and go when
//! the step they answer does.

use std::collections::HashSet;

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::settings::Config;
use talia_native_client::sign_in::{self, Account, Auth, Method, Notice, Phase, Step, Subject};
use talia_native_client::{Call, Follow, News};

use super::Main;
use super::settings::Page;

pub mod terminal;

/// The open sign-in of one provider.
#[derive(Debug)]
pub struct Dialog {
    pub instance: String,
    /// Somebody was signed in when it opened: that they still are is no success by itself.
    change_account: bool,
    saw_active: bool,
}

/// The list of saved ChatGPT accounts, open for one provider.
#[derive(Debug)]
pub struct Picker {
    pub instance: String,
    /// The way that was chosen in the list.
    chosen: String,
}

#[derive(Default)]
pub struct State {
    /// The provider whose sign-in is followed, and the stream's number.
    following: Option<(String, u64)>,
    auth: Option<Auth>,
    /// The stream was refused.
    lost: Option<String>,
    dialog: Option<Dialog>,
    picker: Option<Picker>,
    /// The question before signing out is open, for this provider.
    signing_out: Option<String>,
    /// A call is under way.
    pending: bool,
    error: Option<String>,
    /// What the provider's page showed, to paste back. Claude's page shows a code, which is
    /// masked; others end on an address.
    code: TextEdit,
    masked: bool,
    /// One field for each the provider asks for.
    fields: Vec<TextEdit>,
    /// The attempt and step that `code` and `fields` answer.
    answering: String,
    /// The way to sign in that was chosen; none is the provider's default.
    method: Option<String>,
    methods_open: bool,
    /// A page to open now that the server has taken the consent for it.
    to_open: Option<String>,
    /// Notices put away.
    dismissed: HashSet<String>,
    /// The app runs on the server's machine.
    local: bool,
    /// Where a login asks in a terminal, and how many there have been.
    terminal: Option<terminal::Terminal>,
    terminals: u64,
}

fn secret() -> TextEdit {
    TextEdit::new("").secure()
}

impl State {
    /// A state for the app on the server's machine, or not.
    pub(super) fn at(origin: &str) -> Self {
        Self {
            local: sign_in::is_local(origin),
            ..Self::default()
        }
    }

    /// What was typed for a step goes with the step.
    fn retype(&mut self) {
        let step = self.auth.as_ref().filter(|auth| auth.active()).map(|auth| {
            let kind = match &auth.step {
                Some(Step::Browser { id, .. } | Step::Credentials { id, .. }) => id.as_str(),
                _ => "",
            };
            format!("{}:{kind}", auth.flow.as_deref().unwrap_or_default())
        });
        let step = step.unwrap_or_default();
        if step == self.answering {
            return;
        }
        self.answering = step;
        self.code = self.empty_code();
        self.fields = match self.auth.as_ref().and_then(|auth| auth.step.as_ref()) {
            Some(Step::Credentials { fields, .. }) => fields
                .iter()
                .map(|field| {
                    if field.secret {
                        secret()
                    } else {
                        TextEdit::new("")
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
    }

    fn empty_code(&self) -> TextEdit {
        if self.masked {
            secret()
        } else {
            TextEdit::new("")
        }
    }

    fn heard(&mut self, auth: Auth) {
        if auth.active() {
            // There is nothing to choose while it runs, and the list does not come back after it.
            self.methods_open = false;
            if let Some(dialog) = &mut self.dialog {
                dialog.saw_active = true;
            }
        }
        self.auth = Some(auth);
        self.retype();
    }
}

impl Main {
    /// Follows the sign-in of the provider the window shows one for, if it shows one.
    pub(super) fn sync_sign_in(&mut self) {
        // The same pages show what can be installed.
        self.sync_installs();
        // A provider that is gone takes its dialog and its question with it.
        if self.server_config().loaded() {
            let gone = |id: &str| self.sign_in_subject(id).is_none();
            let dialog = self.sign_in.dialog.as_ref();
            let dialog_gone = dialog.is_some_and(|dialog| gone(&dialog.instance));
            let question_gone = self.sign_in.signing_out.as_deref().is_some_and(gone);
            let picker = self.sign_in.picker.as_ref();
            if picker.is_some_and(|picker| gone(&picker.instance)) {
                self.sign_in.picker = None;
            }
            if dialog_gone {
                self.sign_in.dialog = None;
                self.sign_in.methods_open = false;
                self.sign_in.to_open = None;
            }
            if question_gone {
                self.sign_in.signing_out = None;
            }
        }
        let has_account = |id: &String| {
            self.sign_in_subject(id)
                .is_some_and(|one| one.has_account())
        };
        let wanted = match &self.sign_in.dialog {
            Some(dialog) => Some(dialog.instance.clone()),
            None if self.codex_account_instance().is_some() => self.codex_account_instance(),
            None if self.own_settings_page() == Some(Page::Providers) => {
                self.picked_provider().filter(has_account)
            }
            None => None,
        };
        let followed = self.sign_in.following.as_ref().map(|(id, _)| id.as_str());
        if wanted.as_deref() == followed {
            return;
        }
        if let Some((_, number)) = self.sign_in.following.take() {
            self.unfollow(number);
        }
        self.sign_in.auth = None;
        self.sign_in.lost = None;
        self.sign_in.error = None;
        self.sign_in.terminal = None;
        self.sign_in.method = None;
        self.sign_in.methods_open = false;
        self.sign_in.picker = None;
        self.sign_in.answering.clear();
        self.sign_in.fields.clear();
        self.sign_in.masked = wanted
            .as_deref()
            .and_then(|id| self.sign_in_subject(id))
            .is_some_and(|one| one.driver == "claudeAgent");
        self.sign_in.code = self.sign_in.empty_code();
        let Some(id) = wanted else { return };
        let follow = Follow::always(sign_in::SUBSCRIBE, sign_in::instance(&id));
        let heard = id.clone();
        let number = self.follow(follow, move |main, news| main.sign_in_news(&heard, news));
        self.sign_in.following = Some((id, number));
    }

    /// The provider whose sign-in is followed.
    fn sign_in_followed(&self) -> Option<String> {
        let followed = self.sign_in.following.as_ref();
        followed.map(|(id, _)| id.clone())
    }

    fn follows(&self, id: &str) -> bool {
        self.sign_in
            .following
            .as_ref()
            .is_some_and(|(followed, _)| followed == id)
    }

    fn sign_in_news(&mut self, id: &str, news: News) {
        if !self.follows(id) {
            return;
        }
        match news {
            // The same attempt may still run; what was typed for it stays until a state says
            // otherwise.
            News::Again => {
                self.sign_in.auth = None;
                self.sign_in.lost = None;
                self.lose_sign_in_terminal();
            }
            News::Values(states) => {
                if let Some(state) = states.last() {
                    self.sign_in.heard(Auth::read(state));
                    self.hear_sign_in_terminal();
                }
                self.codex_go_on();
            }
            News::Ended(refusal) => {
                self.sign_in.terminal = None;
                self.sign_in.lost = refusal.map(|refusal| refusal.text);
            }
        }
    }

    /// The state of the followed provider, for scenes and tests.
    pub fn signing(&mut self, state: &Value) {
        self.sign_in.heard(Auth::read(state));
        self.hear_sign_in_terminal();
    }

    #[must_use]
    pub fn auth(&self, id: &str) -> Option<&Auth> {
        self.sign_in.auth.as_ref().filter(|_| self.follows(id))
    }

    #[must_use]
    pub fn sign_in_subject(&self, id: &str) -> Option<Subject> {
        sign_in::subject(self.server_config(), id)
    }

    #[must_use]
    pub fn sign_in_dialog(&self) -> Option<&Dialog> {
        self.sign_in.dialog.as_ref()
    }

    #[must_use]
    pub fn sign_in_pending(&self) -> bool {
        self.sign_in.pending
    }

    #[must_use]
    pub fn code_is_masked(&self) -> bool {
        self.sign_in.masked
    }

    #[must_use]
    pub fn sign_in_code(&self) -> &TextEdit {
        &self.sign_in.code
    }

    #[must_use]
    pub fn sign_in_fields(&self) -> &[TextEdit] {
        &self.sign_in.fields
    }

    pub fn sign_in_code_mut(&mut self) -> &mut TextEdit {
        &mut self.sign_in.code
    }

    pub fn sign_in_field_mut(&mut self, index: usize) -> Option<&mut TextEdit> {
        self.sign_in.fields.get_mut(index)
    }

    /// What went wrong: the last call, the stream, or else the attempt itself.
    #[must_use]
    pub fn sign_in_problem(&self) -> Option<&str> {
        let failed = || {
            let auth = self.sign_in.auth.as_ref()?;
            auth.message
                .as_deref()
                .filter(|_| auth.phase == Phase::Failed)
        };
        self.sign_in
            .error
            .as_deref()
            .or(self.sign_in.lost.as_deref())
            .or_else(failed)
    }

    /// Nothing can be pressed: a call is under way or the state cannot be had.
    #[must_use]
    pub fn sign_in_stopped(&self) -> bool {
        self.sign_in.pending || self.sign_in.lost.is_some()
    }

    #[must_use]
    pub fn sign_in_method(&self) -> Option<&str> {
        self.sign_in.method.as_deref()
    }

    #[must_use]
    pub fn methods_open(&self) -> bool {
        self.sign_in.methods_open
    }

    pub fn toggle_methods(&mut self) {
        self.sign_in.methods_open = !self.sign_in.methods_open;
    }

    pub fn choose_method(&mut self, id: &str) {
        self.sign_in.method = (!id.is_empty()).then(|| id.to_owned());
        self.sign_in.methods_open = false;
    }

    /// The signed-in mark: a change of account that did not succeed leaves the old one.
    #[must_use]
    pub fn sign_in_done(&self, account: &Account<'_>) -> bool {
        let Some(dialog) = &self.sign_in.dialog else {
            return false;
        };
        // For a change of account, that somebody is signed in proves nothing: the old one may
        // still be. The attempt that was watched has to have succeeded.
        let succeeded = account
            .auth
            .is_some_and(|auth| auth.phase == Phase::Succeeded);
        account.signed_in()
            && !account.active()
            && (!dialog.change_account || (dialog.saw_active && succeeded))
    }

    /// Opens the dialog for a provider. With one way to sign in, it starts at once.
    pub fn open_sign_in(&mut self, id: &str, resume: bool) {
        let signed_in = self
            .sign_in_subject(id)
            .is_some_and(|one| one.auth == "authenticated");
        self.sign_in.dialog = Some(Dialog {
            instance: id.to_owned(),
            change_account: signed_in,
            saw_active: resume,
        });
        self.sign_in.error = None;
        self.sync_sign_in();
        let one_way = self.auth(id).is_some_and(|auth| {
            auth.methods.as_ref().is_none_or(|ways| ways.len() <= 1) && !auth.active()
        });
        if !resume && one_way {
            self.start_sign_in();
        }
    }

    /// "Sign in" of the provider's page, where the way stands beside it: starts at once, with the
    /// one that was chosen there.
    pub fn sign_in_from_page(&mut self, id: &str) {
        self.open_sign_in(id, false);
        // Another app may have begun one since the button was drawn: the dialog shows that.
        if !self.auth(id).is_some_and(Auth::active) {
            self.start_sign_in();
        }
    }

    pub fn close_sign_in(&mut self) {
        self.close_sign_in_menu();
        self.sign_in.to_open = None;
        self.sign_in.dialog = None;
        self.sign_in.picker = None;
        self.sign_in.methods_open = false;
        self.sign_in.code = self.sign_in.empty_code();
        self.sign_in.fields.clear();
        self.sign_in.answering.clear();
        self.sign_in.retype();
        self.sync_sign_in();
        // The new account's dialog goes with its sign-in.
        self.codex_go_on();
        // An agent that was added while this one was open.
        self.open_next_sign_in();
        // "Set up all" of the welcome goes on to the next one.
        self.welcome_next_setup();
    }

    /// Sends one call about the sign-in. The state comes from the stream alone: an answer can
    /// be older than what the stream has said since.
    fn about_sign_in(
        &mut self,
        method: &'static str,
        payload: Value,
        then: impl FnOnce(&mut Self) + 'static,
    ) {
        if self.sign_in.pending {
            return;
        }
        self.sign_in.pending = true;
        self.sign_in.error = None;
        let id = payload["instanceId"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        // What is typed here can be a code or a key: no payload of these is printed.
        let call = Call::change(method, payload).private();
        self.call(call, move |main, answer| {
            main.sign_in.pending = false;
            match answer {
                Ok(_) => then(main),
                Err(refusal) => {
                    if main.follows(&id) {
                        let words = match refusal.text.as_str() {
                            "" => sign_in::FAILED,
                            words => words,
                        };
                        main.sign_in.error = Some(words.to_owned());
                    }
                }
            }
        });
    }

    fn account_in_reach(&self) -> Option<(String, &Auth)> {
        let (id, _) = self.sign_in.following.as_ref()?;
        Some((id.clone(), self.sign_in.auth.as_ref()?))
    }

    fn flow(&self) -> Option<(String, String)> {
        let (id, auth) = self.account_in_reach()?;
        Some((id, auth.flow.clone()?))
    }

    pub fn start_sign_in(&mut self) {
        let Some((id, _)) = self.account_in_reach() else {
            return;
        };
        // A way that was chosen and is no longer offered is not sent.
        let offered = self
            .sign_in
            .auth
            .as_ref()
            .and_then(|auth| auth.methods.as_deref());
        let method =
            self.sign_in.method.as_deref().filter(|chosen| {
                offered.is_some_and(|ways| ways.iter().any(|way| way.id == *chosen))
            });
        let payload = sign_in::start(&id, self.sign_in.local, method);
        self.about_sign_in(sign_in::START, payload, |_| {});
    }

    /// Gives the provider what its page showed.
    pub fn send_sign_in_code(&mut self) {
        let Some((id, flow)) = self.flow() else {
            return;
        };
        let pasted = self.sign_in.code.text.trim();
        if pasted.is_empty() {
            return;
        }
        if pasted.len() > sign_in::MAX_INPUT {
            self.sign_in.error = Some("That is too long to be the code.".to_owned());
            return;
        }
        let payload = sign_in::complete(&id, &flow, pasted);
        self.about_sign_in(sign_in::COMPLETE, payload, |main| {
            main.sign_in.code = main.sign_in.empty_code();
        });
    }

    pub fn send_credentials(&mut self) {
        let Some((id, flow)) = self.flow() else {
            return;
        };
        let Some(Step::Credentials { id: step, fields }) = self
            .sign_in
            .auth
            .as_ref()
            .and_then(|auth| auth.step.clone())
        else {
            return;
        };
        let values: Vec<(String, String)> = fields
            .iter()
            .zip(&self.sign_in.fields)
            .map(|(field, edit)| (field.name.clone(), edit.text.clone()))
            .collect();
        let payload = sign_in::credentials(&id, &flow, &step, &values);
        self.about_sign_in(sign_in::RESPOND, payload, |main| {
            for field in &mut main.sign_in.fields {
                field.text.clear();
            }
        });
    }

    /// The step that asks for consent before its page is used.
    fn consent_step(&self) -> Option<&str> {
        match self.sign_in.auth.as_ref()?.step.as_ref()? {
            Step::Browser {
                id, consent: true, ..
            } => Some(id),
            _ => None,
        }
    }

    #[must_use]
    pub fn sign_in_asks_consent(&self) -> bool {
        self.consent_step().is_some()
    }

    /// Tells the provider that the person agrees; `link` is opened once the server has taken it.
    pub fn accept_sign_in_page(&mut self, link: Option<String>) {
        let Some((id, flow)) = self.flow() else {
            return;
        };
        let Some(step) = self.consent_step() else {
            return;
        };
        let payload = sign_in::accept(&id, &flow, step);
        self.about_sign_in(sign_in::RESPOND, payload, |main| {
            main.sign_in.to_open = link;
        });
    }

    /// The page that waits to be opened.
    pub(crate) fn take_page_to_open(&mut self) -> Option<String> {
        self.sign_in.to_open.take()
    }

    pub fn sign_in_failed_to(&mut self, words: &str) {
        self.sign_in.error = Some(words.to_owned());
    }

    /// Gives the attempt up, and closes the dialog if asked.
    pub fn cancel_sign_in(&mut self, close: bool) {
        let Some((id, flow)) = self.flow() else {
            return;
        };
        let payload = sign_in::cancel(&id, &flow);
        self.about_sign_in(sign_in::CANCEL, payload, move |main| {
            // The dialog may have been closed meanwhile, and the next agent's opened.
            let open = main.sign_in_dialog();
            if close && open.is_some_and(|one| one.instance == id) {
                main.close_sign_in();
            }
        });
    }

    #[must_use]
    pub fn signing_out(&self) -> Option<&str> {
        self.sign_in.signing_out.as_deref()
    }

    pub fn ask_sign_out(&mut self, id: &str) {
        self.sign_in.signing_out = Some(id.to_owned());
    }

    pub fn answer_sign_out(&mut self, yes: bool) {
        let Some(id) = self.sign_in.signing_out.take() else {
            return;
        };
        if yes && self.follows(&id) {
            self.about_sign_in(sign_in::LOGOUT, sign_in::instance(&id), |_| {});
        }
    }

    /// Signs in one way that was chosen on the page, without asking again which.
    pub fn sign_in_with(&mut self, id: &str, method: &str) {
        self.open_sign_in(id, false);
        self.choose_method(method);
        self.start_sign_in();
    }

    #[must_use]
    pub fn account_picker(&self) -> Option<&Picker> {
        self.sign_in.picker.as_ref()
    }

    pub fn open_account_picker(&mut self, id: &str) {
        self.sign_in.error = None;
        self.sign_in.picker = Some(Picker {
            instance: id.to_owned(),
            chosen: String::new(),
        });
    }

    pub fn close_account_picker(&mut self) {
        self.sign_in.picker = None;
    }

    pub fn pick_account(&mut self, method: &str) {
        if let Some(picker) = &mut self.sign_in.picker {
            method.clone_into(&mut picker.chosen);
        }
    }

    /// The way the list stands on: what was chosen while it is still there, else the first
    /// saved account, else another one.
    #[must_use]
    pub fn picked_account(&self) -> Option<String> {
        let picker = self.sign_in.picker.as_ref()?;
        if picker.chosen == sign_in::OTHER_ACCOUNT {
            return Some(picker.chosen.clone());
        }
        let auth = self.auth(&picker.instance)?;
        let saved = auth.saved_accounts();
        let ids: Vec<&str> = saved.map(|way| way.id.as_str()).collect();
        let chosen = ids.iter().find(|id| **id == picker.chosen).or(ids.first());
        Some((*chosen.unwrap_or(&sign_in::OTHER_ACCOUNT)).to_owned())
    }

    /// The saved account of this way, while the open list still has it.
    fn saved_way(&self, way: &str) -> Option<&Method> {
        let picker = self.sign_in.picker.as_ref()?;
        let mut saved = self.auth(&picker.instance)?.saved_accounts();
        saved.find(|one| one.id == way)
    }

    /// Connects the way that was drawn on the button: a press never goes to another account
    /// that came to stand there.
    pub fn connect_account(&mut self, way: &str) {
        if way != sign_in::OTHER_ACCOUNT && self.saved_way(way).is_none() {
            return;
        }
        if let Some(picker) = self.sign_in.picker.take() {
            self.sign_in_with(&picker.instance, way);
        }
    }

    /// Forgets the saved account that was drawn on the button, one that was never used.
    pub fn remove_account(&mut self, way: &str) {
        if self.sign_in.pending || !self.saved_way(way).is_some_and(|one| one.can_remove) {
            return;
        }
        let Some(picker) = &mut self.sign_in.picker else {
            return;
        };
        // The list does not move on to the next account: a second press would forget that too.
        sign_in::OTHER_ACCOUNT.clone_into(&mut picker.chosen);
        let id = picker.instance.clone();
        let payload = sign_in::remove_method(&id, way);
        self.about_sign_in(sign_in::REMOVE_METHOD, payload, |_| {});
    }

    /// What is said over the message field of the chosen provider, unless it was put away.
    #[must_use]
    pub fn provider_notice(&self) -> Option<Notice> {
        let config: &Config = self.server_config();
        let chosen = self.selection()?;
        sign_in::notice(config, &chosen.instance_id, &self.environment)
            .filter(|notice| !self.sign_in.dismissed.contains(&notice.key))
    }

    pub fn dismiss_signed_out(&mut self, key: &str) {
        self.sign_in.dismissed.insert(key.to_owned());
    }

    /// Asks the server to look at one provider again.
    pub fn refresh_provider(&mut self, id: &str) {
        let payload = json!({ "instanceId": id, "refreshModels": true, "omitProviders": true });
        self.call(
            Call::read("server.refreshProviders", payload),
            |main, answer| {
                if let Err(refusal) = answer {
                    main.notify(crate::app::notices::Notice::error(refusal.text));
                }
            },
        );
    }
}
