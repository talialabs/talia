//! Signing a provider in again: the `provider.auth.*` calls, what their states say, and the words
//! of the web app's `ProviderAuthenticationSection` and its "signed out" notice.
//!
//! What a sign-in hands this app is private: the link holds the attempt's secrets and the code
//! that is pasted back is one. Nothing here writes either of them anywhere.

use std::fmt;

use serde_json::{Map, Value, json};

use crate::limits::driver_name;
use crate::own_words;
use crate::settings::Config;

/// The stream of one provider's sign-in states.
pub const SUBSCRIBE: &str = "provider.auth.subscribe";
pub const START: &str = "provider.auth.start";
pub const RESPOND: &str = "provider.auth.respond";
pub const COMPLETE: &str = "provider.auth.complete";
pub const CANCEL: &str = "provider.auth.cancel";
pub const LOGOUT: &str = "provider.auth.logout";
/// Forgets one saved way to sign in.
pub const REMOVE_METHOD: &str = "provider.auth.removeMethod";

/// Where the server runs Codex itself it signs in to ChatGPT, and keeps the accounts it knows:
/// this way signs in the last one again,
pub const CHATGPT: &str = "chatgpt";
/// this one takes another account. A Codex of the user's own has `chatgpt` too, never this.
pub const OTHER_ACCOUNT: &str = "chatgpt-change-account";
/// One saved account's way starts so.
const PROFILE: &str = "chatgpt-profile:";

/// What is said when a call fails and says nothing.
pub const FAILED: &str = "Provider sign-in failed. Try again.";

/// What the contract takes of a pasted address or code, and of one field.
pub const MAX_INPUT: usize = 16_384;

#[must_use]
pub fn instance(instance: &str) -> Value {
    json!({ "instanceId": instance })
}

/// Whether the provider's page can send the browser back to the server by itself: only when this
/// app runs on the server's machine, as `isLoopbackHost` judges it.
#[must_use]
pub fn is_local(origin: &str) -> bool {
    url::Url::parse(origin).ok().is_some_and(|origin| {
        matches!(
            origin.host_str(),
            Some("localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]")
        )
    })
}

#[must_use]
pub fn start(id: &str, local: bool, method: Option<&str>) -> Value {
    let mut payload = json!({
        "instanceId": id,
        "callbackMode": if local { "server" } else { "client" },
    });
    if let Some(method) = method {
        payload["methodId"] = method.into();
    }
    payload
}

/// The code of the provider's page, or the address the browser ended on.
#[must_use]
pub fn complete(id: &str, flow: &str, pasted: &str) -> Value {
    json!({ "instanceId": id, "flowId": flow, "callbackUrl": pasted.trim() })
}

/// The person agrees to what the sign-in page will do.
#[must_use]
pub fn accept(id: &str, flow: &str, interaction: &str) -> Value {
    json!({ "instanceId": id, "flowId": flow, "interactionId": interaction,
        "response": { "type": "browser", "action": "accept" } })
}

#[must_use]
pub fn credentials(id: &str, flow: &str, interaction: &str, values: &[(String, String)]) -> Value {
    let values: Map<String, Value> = values
        .iter()
        .map(|(name, value)| (name.clone(), value.as_str().into()))
        .collect();
    json!({ "instanceId": id, "flowId": flow, "interactionId": interaction,
        "response": { "type": "credentials", "values": values } })
}

#[must_use]
pub fn cancel(id: &str, flow: &str) -> Value {
    json!({ "instanceId": id, "flowId": flow })
}

/// The most `data` of one answer to a terminal step, in UTF-16 units.
const TERMINAL_MAX: usize = 4_096;

/// What was typed into a sign-in's terminal, as it is sent: in parts the contract takes, each to
/// be answered before the next goes. No data is still one part.
#[must_use]
pub fn terminal_parts(data: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = data;
    loop {
        let mut units = 0;
        let end = rest
            .char_indices()
            .find(|(_, c)| {
                units += c.len_utf16();
                units > TERMINAL_MAX
            })
            .map_or(rest.len(), |(at, _)| at);
        let (part, left) = rest.split_at(end);
        parts.push(part);
        rest = left;
        if rest.is_empty() {
            return parts;
        }
    }
}

#[must_use]
pub fn terminal_data(id: &str, flow: &str, interaction: &str, data: &str) -> Value {
    json!({ "instanceId": id, "flowId": flow, "interactionId": interaction,
        "response": { "type": "terminal", "data": data } })
}

/// The grid the terminal has here, at most what the contract takes.
#[must_use]
pub fn terminal_size(id: &str, flow: &str, interaction: &str, cols: u16, rows: u16) -> Value {
    json!({ "instanceId": id, "flowId": flow, "interactionId": interaction,
        "response": { "type": "terminal", "data": "",
            "size": { "cols": cols.clamp(1, 500), "rows": rows.clamp(1, 200) } } })
}

/// What a screen that was given `written` units of the output is still to be given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feed<'a> {
    Nothing,
    /// The end of the output, after what is there.
    More(&'a str),
    /// All of it, on an empty screen: what is missing is no longer kept.
    Anew(&'a str),
}

/// The server keeps the end of the output, and says how much there ever was (`offset`), both
/// counted in UTF-16 units (`ProviderAuthTerminal.tsx`).
#[must_use]
pub fn terminal_feed(output: &str, offset: u64, written: u64) -> Feed<'_> {
    if offset == written {
        return Feed::Nothing;
    }
    let Some(missing) = offset.checked_sub(written) else {
        return Feed::Anew(output);
    };
    let mut units = 0;
    for (at, c) in output.char_indices().rev() {
        units += c.len_utf16() as u64;
        if units >= missing {
            return Feed::More(&output[at..]);
        }
    }
    Feed::Anew(output)
}

/// A link is opened only when it is a web address.
#[must_use]
pub fn is_web_address(link: &str) -> bool {
    url::Url::parse(link).is_ok_and(|link| matches!(link.scheme(), "http" | "https"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Starting,
    Waiting,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Method {
    pub id: String,
    pub name: String,
    /// The account it signs in, where the server says.
    pub email: Option<String>,
    /// It is a saved account that was never used, and may be forgotten.
    pub can_remove: bool,
}

/// Without whose account it is, so that a state can be logged.
impl fmt::Debug for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Method")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[must_use]
pub fn remove_method(id: &str, method: &str) -> Value {
    json!({ "instanceId": id, "methodId": method })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub label: String,
    pub secret: bool,
}

/// What the person is asked to do.
#[derive(Clone, PartialEq, Eq)]
pub enum Step {
    Browser {
        id: String,
        consent: bool,
        /// The provider's page shows something to paste back.
        takes_code: bool,
    },
    DeviceCode {
        code: String,
    },
    /// A login program asks in a terminal. What it printed, and how much it ever printed.
    Terminal {
        id: String,
        output: String,
        offset: u64,
    },
    Credentials {
        id: String,
        fields: Vec<Field>,
    },
}

/// One state of a provider's sign-in.
#[derive(Clone, PartialEq, Eq)]
pub struct Auth {
    pub phase: Phase,
    pub flow: Option<String>,
    pub link: Option<String>,
    pub message: Option<String>,
    pub methods: Option<Vec<Method>>,
    pub step: Option<Step>,
}

/// Without the link and the device code, so that a state can be logged.
impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Auth")
            .field("phase", &self.phase)
            .field("flow", &self.flow.is_some())
            .field("link", &self.link.is_some())
            .finish_non_exhaustive()
    }
}

fn string(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

impl Auth {
    #[must_use]
    pub fn read(state: &Value) -> Self {
        let phase = match state["phase"].as_str() {
            Some("starting") => Phase::Starting,
            Some("waiting") => Phase::Waiting,
            Some("verifying") => Phase::Verifying,
            Some("succeeded") => Phase::Succeeded,
            Some("failed") => Phase::Failed,
            Some("cancelled") => Phase::Cancelled,
            _ => Phase::Idle,
        };
        let asked = &state["interaction"];
        let id = string(&asked["id"]).unwrap_or_default();
        let step = match asked["type"].as_str() {
            Some("browser") => Some(Step::Browser {
                id,
                consent: asked["requiresConsent"] == json!(true),
                takes_code: asked["acceptsCallback"] == json!(true),
            }),
            Some("deviceCode") => Some(Step::DeviceCode {
                code: string(&asked["userCode"]).unwrap_or_default(),
            }),
            Some("terminal") => {
                let output = asked["output"].as_str().unwrap_or_default();
                let all = || output.encode_utf16().count() as u64;
                Some(Step::Terminal {
                    id,
                    output: output.to_owned(),
                    offset: asked["outputOffset"].as_u64().unwrap_or_else(all),
                })
            }
            Some("credentials") => Some(Step::Credentials {
                id,
                fields: asked["fields"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|field| {
                        Some(Field {
                            name: string(&field["name"])?,
                            label: string(&field["label"])?,
                            secret: field["secret"] == json!(true),
                        })
                    })
                    .collect(),
            }),
            _ => None,
        };
        let link = string(&asked["url"]).or_else(|| string(&state["authorizationUrl"]));
        Self {
            phase,
            flow: string(&state["flowId"]),
            link,
            message: string(&state["message"]).map(|text| own_words::said(&text).into_owned()),
            methods: state["methods"].as_array().map(|methods| {
                methods
                    .iter()
                    .filter_map(|method| {
                        Some(Method {
                            id: string(&method["id"])?,
                            name: string(&method["name"])?,
                            email: string(&method["accountEmail"]),
                            can_remove: method["canRemove"] == json!(true),
                        })
                    })
                    .collect()
            }),
            step,
        }
    }

    #[must_use]
    pub fn active(&self) -> bool {
        matches!(
            self.phase,
            Phase::Starting | Phase::Waiting | Phase::Verifying
        )
    }

    /// The accounts are ChatGPT's, kept by the server.
    #[must_use]
    pub fn has_chatgpt_accounts(&self) -> bool {
        self.ways().any(|way| way.id == OTHER_ACCOUNT)
    }

    /// The accounts the server has saved, the one in use or used last first.
    pub fn saved_accounts(&self) -> impl Iterator<Item = &Method> {
        self.ways().filter(|way| way.id.starts_with(PROFILE))
    }

    /// The address of one way's account, where the server says it.
    #[must_use]
    pub fn email_of(&self, method: &str) -> Option<&str> {
        self.ways().find(|way| way.id == method)?.email.as_deref()
    }

    fn ways(&self) -> impl Iterator<Item = &Method> {
        self.methods.iter().flatten()
    }

    /// Whether there is a field for what the provider's page shows.
    #[must_use]
    pub fn takes_code(&self) -> bool {
        self.link.is_some()
            && match &self.step {
                Some(Step::Browser { takes_code, .. }) => *takes_code,
                None => true,
                Some(_) => false,
            }
    }
}

/// What the configuration says of the provider that is signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    pub instance: String,
    pub driver: String,
    pub name: String,
    pub enabled: bool,
    pub installed: bool,
    /// `authenticated`, `unauthenticated` or `unknown`.
    pub auth: String,
    auth_type: String,
    status: String,
    message: Option<String>,
    can_authenticate: Option<bool>,
    can_logout: Option<bool>,
    pub documentation: Option<String>,
}

#[must_use]
pub fn subject(config: &Config, id: &str) -> Option<Subject> {
    let one = config.value()["providers"]
        .as_array()?
        .iter()
        .find(|one| one["instanceId"] == id)?;
    let driver = string(&one["driver"]).unwrap_or_default();
    let name = one["displayName"].as_str().map(str::trim);
    Some(Subject {
        instance: id.to_owned(),
        name: match name {
            Some(name) if !name.is_empty() => name.to_owned(),
            _ => driver_name(&driver).to_owned(),
        },
        driver,
        enabled: one["enabled"] == json!(true),
        installed: one["installed"] == json!(true),
        auth: string(&one["auth"]["status"]).unwrap_or_else(|| "unknown".to_owned()),
        auth_type: string(&one["auth"]["type"]).unwrap_or_default(),
        status: string(&one["status"]).unwrap_or_default(),
        message: string(&one["message"]),
        can_authenticate: one["setup"]["canAuthenticate"].as_bool(),
        can_logout: one["auth"]["canLogout"].as_bool(),
        documentation: string(&one["setup"]["documentationUrl"]),
    })
}

impl Subject {
    /// Whether the web app has an account section for this provider at all. A server that says
    /// nothing about its setup offers no sign-in (talia sends an enabled Cursor like that).
    #[must_use]
    pub fn has_account(&self) -> bool {
        self.can_authenticate == Some(true) || (self.driver == "acpRegistry" && self.installed)
    }
}

/// The account of one provider as the section shows it: the configuration and the sign-in's state.
pub struct Account<'a> {
    pub subject: &'a Subject,
    pub auth: Option<&'a Auth>,
}

impl Account<'_> {
    #[must_use]
    pub fn active(&self) -> bool {
        self.auth.is_some_and(Auth::active)
    }

    #[must_use]
    pub fn signed_in(&self) -> bool {
        self.subject.auth == "authenticated"
            || (self.subject.auth == "unknown"
                && self.auth.is_some_and(|auth| auth.phase == Phase::Succeeded))
    }

    /// The provider offers no way to sign in from here.
    #[must_use]
    pub fn needs_setup_elsewhere(&self) -> bool {
        let none = |auth: &Auth| auth.methods.as_ref().is_some_and(Vec::is_empty);
        !self.active()
            && !self.signed_in()
            && (self.subject.can_authenticate == Some(false)
                || (self.subject.driver == "acpRegistry" && self.auth.is_some_and(none)))
    }

    fn uses_credentials(&self) -> bool {
        self.subject.driver == "antigravity"
            && matches!(
                self.subject.auth_type.as_str(),
                "gemini-api-key" | "agent-platform"
            )
    }

    #[must_use]
    pub fn offers_sign_in(&self) -> bool {
        !self.active()
            && !self.needs_setup_elsewhere()
            && self.subject.can_authenticate != Some(false)
    }

    #[must_use]
    pub fn can_start(&self) -> bool {
        self.offers_sign_in()
            && self.subject.enabled
            && self.subject.installed
            && self.auth.is_some()
    }

    /// The line under "ChatGPT account" (`CodexSetupSection`); `asked` is the way that was last
    /// chosen. None where somebody is signed in and nothing is under way.
    #[must_use]
    pub fn chatgpt_description(&self, asked: Option<&str>) -> Option<String> {
        let auth = self.auth?;
        if auth.active() || matches!(auth.phase, Phase::Failed | Phase::Cancelled) {
            let email = asked.and_then(|way| auth.email_of(way));
            return Some(match email.filter(|_| auth.phase == Phase::Waiting) {
                Some(email) => format!("Continue as {email} on OpenAI."),
                None => auth
                    .message
                    .clone()
                    .unwrap_or_else(|| "Finish signing in in your browser.".to_owned()),
            });
        }
        (!self.signed_in()).then(|| {
            auth.email_of(CHATGPT)
                .unwrap_or("Use your ChatGPT subscription.")
                .to_owned()
        })
    }

    /// Signed out here, but the provider could not be told: the server says so.
    #[must_use]
    pub fn signed_out_locally(&self) -> Option<&str> {
        let auth = self.auth.filter(|auth| auth.phase == Phase::Idle)?;
        auth.message
            .as_deref()
            .filter(|message| message.starts_with("Signed out locally."))
    }

    #[must_use]
    pub fn can_sign_out(&self) -> bool {
        !self.active()
            && self.signed_in()
            && self
                .subject
                .can_logout
                .or(self.subject.can_authenticate)
                .unwrap_or_default()
    }

    /// The line under "Account".
    #[must_use]
    pub fn description(&self, environment: &str) -> String {
        if let Some(auth) = self.auth.filter(|auth| auth.active()) {
            let terminal = matches!(auth.step, Some(Step::Terminal { .. }));
            let credentials =
                matches!(auth.step, Some(Step::Credentials { .. })) && auth.link.is_none();
            if auth.phase == Phase::Starting {
                return auth
                    .message
                    .clone()
                    .unwrap_or_else(|| self.connecting().to_owned());
            }
            if let (None, Some(message)) = (&auth.step, &auth.message) {
                return message.clone();
            }
            return if auth.phase == Phase::Verifying {
                self.checking().to_owned()
            } else if terminal {
                "Complete sign-in in the terminal.".to_owned()
            } else if credentials {
                "Enter your credentials to continue.".to_owned()
            } else {
                "Finish signing in in your browser.".to_owned()
            };
        }
        if self.signed_in() {
            "Signed in.".to_owned()
        } else if self.needs_setup_elsewhere() {
            "No in-app sign-in advertised. Follow the provider's docs to finish setup.".to_owned()
        } else if self.uses_credentials() {
            format!("Connect on {environment} to load models.")
        } else {
            format!("Sign in on {environment}.")
        }
    }

    #[must_use]
    pub fn connecting(&self) -> &'static str {
        if self.uses_credentials() {
            "Connecting…"
        } else {
            "Starting sign-in…"
        }
    }

    #[must_use]
    pub fn checking(&self) -> &'static str {
        if self.uses_credentials() {
            "Checking credentials and loading models…"
        } else {
            "Checking your account…"
        }
    }

    #[must_use]
    pub fn start_label(&self) -> &'static str {
        let failed = self
            .auth
            .is_some_and(|auth| matches!(auth.phase, Phase::Failed | Phase::Cancelled));
        match (self.signed_in(), failed, self.uses_credentials()) {
            (true, ..) => "Change account",
            (false, true, true) => "Retry connection",
            (false, true, false) => "Retry sign-in",
            (false, false, true) => "Connect",
            (false, false, false) => "Sign in",
        }
    }

    #[must_use]
    pub fn title(&self) -> String {
        if self.uses_credentials() {
            format!("Connect {}", self.subject.name)
        } else {
            format!("Sign in to {}", self.subject.name)
        }
    }

    #[must_use]
    pub fn subtitle(&self, environment: &str) -> String {
        if self.uses_credentials() {
            format!("Connect on {environment} to load models.")
        } else {
            format!("Sign in on {environment}.")
        }
    }

    /// Why the last attempt did not work.
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        self.auth
            .filter(|auth| auth.phase == Phase::Failed)
            .and_then(|auth| auth.message.as_deref())
    }
}

/// What is asked before signing out, and what it does.
#[must_use]
pub fn sign_out_question(provider: &str, environment: &str) -> (String, &'static str) {
    (
        format!("Sign out of {provider} on {environment}?"),
        "This stops running threads that share this sign-in. Thread history is kept.",
    )
}

/// What kind of trouble, which picks the sign beside the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// It can be set up from here.
    Setup,
    SignedOut,
    NoModels,
    Warning,
    Error,
}

/// The button that leads on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// "Set up …", which leaves no "Refresh" beside it.
    SetUp(String),
    /// "Provider setup".
    ProviderSetup,
    /// "Open terminal": its sign-in runs in its own command.
    Terminal,
}

/// The notice over the message field for a provider that cannot be used as it stands
/// (`providerStatusBannerItem`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub instance: String,
    /// What was put away stays away until one of its parts changes.
    pub key: String,
    pub sign: Sign,
    pub title: String,
    pub words: String,
    pub way: Option<Way>,
    /// What the button that puts it away is called.
    pub dismiss: String,
}

/// The driver's name as the notice writes it (`formatProviderDriverKindLabel`).
fn spelled(driver: &str) -> String {
    let mut words = String::new();
    let mut lower = false;
    for letter in driver.chars() {
        if lower && letter.is_ascii_uppercase() {
            words.push(' ');
        }
        lower = letter.is_ascii_lowercase();
        words.push(if matches!(letter, '_' | '-') {
            ' '
        } else {
            letter
        });
    }
    let mut before = ' ';
    let capital = words.trim().chars().map(|letter| {
        let first = !(before.is_ascii_alphanumeric() || before == '_');
        before = letter;
        if first {
            letter.to_ascii_uppercase()
        } else {
            letter
        }
    });
    // Runs of `_` and `-` are one blank.
    let mut name = String::new();
    for letter in capital {
        if !(letter == ' ' && name.ends_with(' ')) {
            name.push(letter);
        }
    }
    name
}

#[must_use]
pub fn notice(config: &Config, id: &str, environment: &str) -> Option<Notice> {
    let one = config.value()["providers"]
        .as_array()?
        .iter()
        .find(|one| one["instanceId"] == id)?;
    let of = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let (driver, status) = (of(&one["driver"]), of(&one["status"]));
    if status == "disabled" {
        return None;
    }
    let auth = of(&one["auth"]["status"]);
    let installed = one["installed"] == json!(true);
    let unauthenticated = auth == "unauthenticated";
    let advisory = &one["compatibilityAdvisory"];
    let broken = advisory["status"] == "broken";
    let incompatible = !(status == "error" && unauthenticated)
        && (broken || status == "ready" && advisory["status"] == "unsupported");
    let version = of(&one["version"]);
    let message = of(&one["message"]);
    let parts = if incompatible {
        let advised = [of(&advisory["status"]), of(&advisory["message"])];
        [
            id.to_owned(),
            advised[0].clone(),
            version.clone(),
            advised[1].clone(),
        ]
    } else {
        let unknown = driver == "antigravity" && installed && status == "warning";
        if status == "ready" || unknown && auth == "unknown" {
            return None;
        }
        [id.to_owned(), status.clone(), auth.clone(), message.clone()]
    };
    let name = match one["displayName"].as_str().map(str::trim) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => spelled(&driver),
    };
    let notice = |sign, title, words, way, dismiss| {
        Some(Notice {
            instance: id.to_owned(),
            key: parts.join("\0"),
            sign,
            title,
            words,
            way,
            dismiss,
        })
    };
    let can = |what: &str| one["setup"][what] == json!(true);
    let missing = !installed && can("canInstall");
    if missing || installed && unauthenticated && can("canAuthenticate") {
        let computer = match environment.trim() {
            "" => "this computer",
            computer => computer,
        };
        let (title, words) = if missing {
            (
                format!("{name} is not set up on {computer}"),
                "Install it and sign in. It takes about a minute.",
            )
        } else {
            (
                format!("{name} is not signed in on {computer}"),
                "Sign in to use it here.",
            )
        };
        let way = Way::SetUp(format!("Set up {name}"));
        let dismiss = format!("Dismiss {name} setup");
        return notice(Sign::Setup, title, words.to_owned(), Some(way), dismiss);
    }
    let signed_out = status == "error" && unauthenticated;
    let no_models = status == "warning"
        && installed
        && !unauthenticated
        && one["models"].as_array().is_none_or(Vec::is_empty);
    let has_setup = driver == "antigravity" || can("canAuthenticate") || can("canInstall");
    let title = if signed_out {
        format!("{name} signed out")
    } else if incompatible && broken {
        format!("{name} {version} is known to be broken")
    } else if incompatible {
        format!("{name} {version} is unsupported")
    } else if no_models {
        format!("{name} has no models")
    } else if status == "error" {
        format!("{name} unavailable")
    } else {
        format!("{name} limited")
    };
    let advised = advisory["message"].as_str();
    let words = if let Some(words) = advised.filter(|_| incompatible) {
        words.to_owned()
    } else if let Some(words) =
        advised.filter(|words| !unauthenticated && broken && !words.is_empty())
    {
        words.to_owned()
    } else if !message.is_empty() {
        message.clone()
    } else if !installed && has_setup {
        let provider = spelled(&driver);
        format!("Open provider setup to install {provider} on this environment.")
    } else if unauthenticated && driver == "antigravity" {
        "Open provider setup to sign in with Google.".to_owned()
    } else if unauthenticated && has_setup {
        "Open provider setup to sign in.".to_owned()
    } else if unauthenticated {
        "Sign in via the CLI to authenticate again.".to_owned()
    } else if status == "ready" {
        "No models are available for this provider.".to_owned()
    } else if status == "error" {
        format!("{name} provider is unavailable.")
    } else {
        format!("{name} provider has limited availability.")
    };
    let sign = if signed_out {
        Sign::SignedOut
    } else if no_models {
        Sign::NoModels
    } else if !(incompatible && broken) && (status == "warning" || incompatible) {
        Sign::Warning
    } else {
        Sign::Error
    };
    let way = if has_setup {
        Some(Way::ProviderSetup)
    } else {
        signed_out.then_some(Way::Terminal)
    };
    let kind = match status.as_str() {
        "error" => "error",
        "warning" => "warning",
        "ready" => "ready",
        _ => "disabled",
    };
    let dismiss = format!("Dismiss {name} provider {kind}");
    notice(sign, title, words, way, dismiss)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(provider: &Value) -> Config {
        let mut config = Config::default();
        config.apply(&json!({"type": "snapshot", "config": {"providers": [provider]}}));
        config
    }

    fn signed_out() -> Value {
        json!({"instanceId": "work", "driver": "claudeAgent", "displayName": "Claude Work",
            "enabled": true, "installed": true, "status": "error", "message": "Claude is signed out.",
            "auth": {"status": "unauthenticated"}, "setup": {"canAuthenticate": true}})
    }

    fn state(phase: &str) -> Value {
        json!({"instanceId": "work", "phase": phase, "flowId": "f-1", "authorizationUrl": null,
            "expiresAt": null, "message": null})
    }

    #[test]
    fn chatgpt_accounts_are_told_from_the_users_own_codex() {
        let mut own = state("idle");
        own["methods"] = json!([{"id": "chatgpt", "name": "ChatGPT account"},
            {"id": "apiKey", "name": "API key"}]);
        assert!(!Auth::read(&own).has_chatgpt_accounts());

        let mut held = state("idle");
        held["methods"] = json!([
            {"id": "chatgpt", "name": "Sign in with ChatGPT", "accountEmail": "a@example.com"},
            {"id": "chatgpt-change-account", "name": "Use a different ChatGPT account"},
            {"id": "chatgpt-profile:c1", "name": "a@example.com · Work",
             "accountEmail": "a@example.com", "canRemove": false},
            {"id": "chatgpt-profile:c2", "name": "ChatGPT account · New", "canRemove": true}]);
        let auth = Auth::read(&held);
        assert!(auth.has_chatgpt_accounts());
        let saved: Vec<_> = auth.saved_accounts().map(|way| way.can_remove).collect();
        assert_eq!(saved, [false, true]);
        assert_eq!(auth.email_of(CHATGPT), Some("a@example.com"));
        assert_eq!(auth.email_of("chatgpt-profile:c2"), None);
        // Nobody's address reaches a log.
        assert!(!format!("{auth:?}").contains("example.com"));
    }

    #[test]
    fn the_callback_comes_back_only_on_the_servers_own_machine() {
        assert!(is_local("http://127.0.0.1:4773"));
        assert!(is_local("http://localhost:4773"));
        assert!(is_local("http://[::1]:4773"));
        assert!(!is_local("https://devbox.example:4773"));
        assert_eq!(start("work", false, None)["callbackMode"], "client");
        assert_eq!(start("work", true, Some("sso"))["methodId"], "sso");
        assert!(start("work", true, None).get("methodId").is_none());
    }

    #[test]
    fn only_web_addresses_are_opened() {
        assert!(is_web_address("https://claude.ai/oauth/authorize?a=1"));
        assert!(!is_web_address("file:///etc/passwd"));
        assert!(!is_web_address("javascript:alert(1)"));
    }

    #[test]
    fn a_state_says_what_to_do_and_keeps_the_link_out_of_a_log() {
        let mut value = state("waiting");
        value["interaction"] = json!({"type": "browser", "id": "f-1", "url": "https://claude.ai/x?code=secret",
            "requiresConsent": false, "acceptsCallback": true});
        let auth = Auth::read(&value);
        assert!(auth.active() && auth.takes_code());
        assert_eq!(
            auth.link.as_deref(),
            Some("https://claude.ai/x?code=secret")
        );
        assert!(!format!("{auth:?}").contains("secret"));
        value["interaction"]["acceptsCallback"] = false.into();
        assert!(!Auth::read(&value).takes_code());
        value["interaction"] =
            json!({"type": "deviceCode", "id": "d", "url": "https://x.test", "userCode": "AB-12"});
        let device = Auth::read(&value);
        assert!(!device.takes_code());
        assert!(!format!("{device:?}").contains("AB-12"));
    }

    #[test]
    fn the_section_follows_the_web_app() {
        let subject = subject(&config(&signed_out()), "work").expect("a provider");
        let idle = Auth::read(&state("idle"));
        let account = Account {
            subject: &subject,
            auth: Some(&idle),
        };
        assert!(account.can_start() && !account.can_sign_out());
        assert_eq!(account.start_label(), "Sign in");
        assert_eq!(account.description("devbox"), "Sign in on devbox.");
        assert_eq!(account.title(), "Sign in to Claude Work");
        // Without its first state there is nothing to start.
        assert!(
            !Account {
                subject: &subject,
                auth: None
            }
            .can_start()
        );
        let mut failed = state("failed");
        failed["message"] = "Claude Code could not finish sign-in. Start sign-in again.".into();
        let failed = Auth::read(&failed);
        let account = Account {
            subject: &subject,
            auth: Some(&failed),
        };
        assert_eq!(account.start_label(), "Retry sign-in");
        assert!(account.failure().is_some());
        let waiting = Auth::read(&state("verifying"));
        let account = Account {
            subject: &subject,
            auth: Some(&waiting),
        };
        assert_eq!(account.description("devbox"), "Checking your account…");
        assert!(!account.can_start());
    }

    #[test]
    fn a_signed_out_provider_is_said_over_the_message_field() {
        let said = notice(&config(&signed_out()), "work", "devbox").expect("a notice");
        assert_eq!(said.title, "Claude Work is not signed in on devbox");
        assert_eq!(said.way, Some(Way::SetUp("Set up Claude Work".to_owned())));
        let mut fine = signed_out();
        fine["status"] = "ready".into();
        fine["auth"]["status"] = "authenticated".into();
        assert_eq!(notice(&config(&fine), "work", "devbox"), None);
    }

    #[test]
    fn a_provider_is_said_of_as_the_web_app_says_of_it() {
        let cases = include_str!("../tests/upstream/expected/provider_banner.json");
        let cases: Vec<Value> = serde_json::from_str(cases).expect("the recorded providers");
        for case in cases {
            let said = notice(
                &config(&case["provider"]),
                "work",
                case["environment"].as_str().expect("a name"),
            );
            let said = said.map(|said| {
                let (icon, variant) = match said.sign {
                    Sign::Setup => ("info", "info"),
                    Sign::SignedOut => ("key", "warning"),
                    Sign::NoModels => ("bot-off", "warning"),
                    Sign::Warning => ("triangle", "warning"),
                    Sign::Error => ("circle", "error"),
                };
                let buttons: Vec<String> = match said.way {
                    Some(Way::SetUp(label)) => vec![label],
                    way => way
                        .map(|way| match way {
                            Way::Terminal => "Open terminal".to_owned(),
                            _ => "Provider setup".to_owned(),
                        })
                        .into_iter()
                        .chain(["Refresh".to_owned()])
                        .collect(),
                };
                json!({"key": said.key, "variant": variant, "icon": icon, "title": said.title,
                    "words": said.words, "buttons": buttons, "dismiss": said.dismiss})
            });
            let expected = Some(&case["expected"]).filter(|value| !value.is_null());
            assert_eq!(said.as_ref(), expected, "{}", case["provider"]);
        }
    }

    #[test]
    fn what_is_typed_goes_in_parts_the_contract_takes() {
        assert_eq!(terminal_parts(""), [""]);
        assert_eq!(terminal_parts("ls\r"), ["ls\r"]);
        // A letter of two units is not cut.
        let long = format!("{}😀z", "a".repeat(TERMINAL_MAX - 1));
        let parts = terminal_parts(&long);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].len(), TERMINAL_MAX - 1);
        assert_eq!(parts[1], "😀z");
        assert_eq!(parts.concat(), long);
    }

    #[test]
    fn a_screen_is_given_what_it_has_not_had() {
        assert_eq!(terminal_feed("", 0, 0), Feed::Nothing);
        assert_eq!(terminal_feed("abc", 3, 0), Feed::More("abc"));
        assert_eq!(terminal_feed("abc😀", 5, 3), Feed::More("😀"));
        assert_eq!(terminal_feed("abc", 3, 3), Feed::Nothing);
        // More was printed than is kept, or it is another run.
        assert_eq!(terminal_feed("abc", 9, 2), Feed::Anew("abc"));
        assert_eq!(terminal_feed("ab", 2, 7), Feed::Anew("ab"));
    }

    #[test]
    fn a_terminal_step_is_read_with_its_output() {
        let mut asked = state("waiting");
        asked["interaction"] = json!({"type": "terminal", "id": "terminal", "output": "Code: 😀"});
        assert!(matches!(
            Auth::read(&asked).step,
            Some(Step::Terminal { id, output, offset: 8 }) if id == "terminal" && output == "Code: 😀"
        ));
        asked["interaction"]["outputOffset"] = 20_000.into();
        assert!(matches!(
            Auth::read(&asked).step,
            Some(Step::Terminal { offset: 20_000, .. })
        ));
        assert_eq!(
            terminal_size("w", "f", "terminal", 900, 0)["response"]["size"],
            json!({"cols": 500, "rows": 1})
        );
    }
}
