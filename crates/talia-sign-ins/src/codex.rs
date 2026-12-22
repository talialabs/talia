//! Signing in to Codex: upstream's `CodexCliAuth.ts`.
//!
//! Each sign-in starts a `codex app-server` of its own in the account's home and
//! drives its `account/login/*`. Codex keeps the credentials and is the only one
//! to open `auth.json`. An API key goes from the person into one request to it
//! and nowhere else, and what Codex says about a failure is never repeated.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_codex::home::{HomeError, Layout};
use talia_codex::settings::Instance;
use talia_codex_client::{Client, Error, Handler, RequestError};
use talia_kernel::Env;
use talia_prims::clock::timeout;
use talia_prims::js;
use tokio::sync::{mpsc, oneshot};

use crate::OnChanged;
use crate::flow::{Attempt, CallbackMode, Field, Interaction, Method, Refused, SignIn, refused};

const LOGOUT_TIMEOUT: Duration = Duration::from_secs(30);
/// For Codex to give a login up, before it is ended anyway.
const CANCEL_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_USER_CODE: usize = 256;
const API_KEY: &str = "apiKey";

pub struct CodexSignIn {
    pub instance: Instance,
    pub env: Env,
    /// Checks the instance again.
    pub on_changed: OnChanged,
}

/// Passes on which logins have ended.
struct Ended(mpsc::UnboundedSender<Value>);

#[async_trait]
impl Handler for Ended {
    async fn notification(&self, method: &str, params: Value) {
        if method == "account/login/completed" {
            let _ = self.0.send(params);
        }
    }

    async fn request(&self, method: &str, _params: Value) -> Result<Value, Error> {
        Err(RequestError::method_not_found(method).into())
    }

    async fn terminated(&self, _error: &Error) {}
}

/// An app-server for one sign-in, and how far that is.
struct Login {
    client: Client,
    ended: tokio::sync::Mutex<mpsc::UnboundedReceiver<Value>>,
    progress: Mutex<Progress>,
}

#[derive(Default)]
struct Progress {
    /// The login Codex waits for, to be given up if nobody does any more.
    pending: Option<String>,
    /// Codex was asked for one. It stores the credentials before it says so,
    /// so from here on they may be others.
    asked: bool,
}

/// Codex's words when OpenAI refuses a device code to this account or server.
fn refuses_device_code(message: &str) -> bool {
    static WORDS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        let words =
            "(?i)device code login is not enabled|device code request failed with status 40[34]";
        regex::Regex::new(words).expect("the pattern is a constant")
    });
    WORDS.is_match(message)
}

fn login_failure(message: Option<&str>) -> Refused {
    refused(
        "start",
        if message.is_some_and(refuses_device_code) {
            "ChatGPT refused device code sign-in. Turn on device code sign-in for Codex in ChatGPT security settings, or use an API key."
        } else {
            "Codex could not finish ChatGPT sign-in. Start again."
        },
    )
}

fn is_web_link(url: &str) -> bool {
    let starts = |scheme: &str| {
        let start = url.get(..scheme.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    };
    starts("https://") || starts("http://")
}

impl Login {
    fn progress(&self) -> std::sync::MutexGuard<'_, Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn stopped(&self) -> Refused {
        self.client.ended().await;
        refused(
            "start",
            "Codex stopped before sign-in finished. Start again.",
        )
    }

    async fn initialize(&self, operation: &'static str) -> Result<(), Refused> {
        let failed = |_| refused(operation, "Could not start Codex. Try again.");
        initialize(&self.client).await.map_err(failed)
    }

    /// Until Codex says how the login `id` went.
    async fn completed(&self, id: &str) -> Value {
        let mut ended = self.ended.lock().await;
        loop {
            match ended.recv().await {
                Some(login) if login["loginId"] == id => return login,
                Some(_) => {}
                // The app-server is gone, which `stopped` tells.
                None => std::future::pending().await,
            }
        }
    }

    async fn with_chatgpt(&self, attempt: &Attempt) -> Result<(), Refused> {
        // Codex waits for the browser on a port of this machine, which only a
        // browser that runs here can reach.
        let here = attempt.callback.mode == Some(CallbackMode::Server);
        let kind = if here { "chatgpt" } else { "chatgptDeviceCode" };
        self.progress().asked = true;
        let started = self
            .client
            .request("account/login/start", Some(json!({ "type": kind })))
            .await
            .map_err(|error| {
                login_failure(error.as_request().map(|error| error.message.as_str()))
            })?;
        let text = |key: &str| {
            let text = started[key].as_str();
            text.ok_or_else(|| login_failure(None))
        };
        let in_browser = match text("type")? {
            "chatgpt" => true,
            "chatgptDeviceCode" => false,
            _ => {
                return Err(refused(
                    "start",
                    "Codex returned an unexpected sign-in response.",
                ));
            }
        };
        let id = text("loginId")?;
        self.progress().pending = Some(id.to_owned());

        let url = text(if in_browser {
            "authUrl"
        } else {
            "verificationUrl"
        })?;
        if !is_web_link(url) {
            return Err(refused("start", "Codex returned an invalid sign-in link."));
        }
        let url = url.to_owned();
        let _replies = attempt.ask(if in_browser {
            Interaction::Browser {
                id: "browser".to_owned(),
                url,
                requires_consent: false,
                accepts_callback: Some(false),
                callback_kind: None,
            }
        } else {
            let user_code = js::trim(text("userCode")?);
            if user_code.is_empty() || user_code.encode_utf16().count() > MAX_USER_CODE {
                return Err(refused("start", "Codex returned an invalid device code."));
            }
            Interaction::DeviceCode {
                id: "deviceCode".to_owned(),
                url,
                user_code: user_code.to_owned(),
            }
        });

        let login = tokio::select! {
            biased;
            login = self.completed(id) => login,
            stopped = self.stopped() => return Err(stopped),
        };
        self.progress().pending = None;
        if login["success"] != true {
            return Err(login_failure(login["error"].as_str()));
        }
        self.confirm(attempt).await
    }

    async fn with_api_key(&self, attempt: &Attempt) -> Result<(), Refused> {
        let mut replies = attempt.ask(Interaction::Credentials {
            id: API_KEY.to_owned(),
            fields: vec![Field {
                name: API_KEY,
                label: "OpenAI API key",
                secret: true,
            }],
        });
        let (enter, entered) = oneshot::channel();
        // The first key is taken; whoever sends another is not told that.
        let answers = async {
            let mut enter = Some(enter);
            loop {
                let reply = replies.next().await;
                let key = js::trim(reply.field(API_KEY)).to_owned();
                if key.is_empty() {
                    reply.answer(Err(refused("respond", "Enter an OpenAI API key.")));
                    continue;
                }
                if let Some(enter) = enter.take() {
                    let _ = enter.send(key);
                }
                reply.answer(Ok(()));
            }
        };
        let login = async {
            let stopped = || refused("start", "Sign-in was given up.");
            let key = tokio::select! {
                key = entered => key.map_err(|_| stopped())?,
                stopped = self.stopped() => return Err(stopped),
            };
            let params = json!({ "type": API_KEY, API_KEY: key });
            self.progress().asked = true;
            let asked = self.client.request("account/login/start", Some(params));
            // Codex may repeat the key in its answer.
            let refusal = |_| refused("start", "Codex did not accept the API key.");
            asked.await.map_err(refusal)
        };
        tokio::select! {
            login = login => login?,
            () = answers => return Err(refused("start", "Sign-in was given up.")),
        };
        self.confirm(attempt).await
    }

    /// Codex itself says whether somebody is signed in.
    async fn confirm(&self, attempt: &Attempt) -> Result<(), Refused> {
        attempt.verifying();
        let params = json!({ "refreshToken": false });
        let read = self.client.request("account/read", Some(params)).await;
        let read =
            read.map_err(|_| refused("verify", "Codex could not confirm the sign-in. Try again."))?;
        if read["account"].is_null() {
            return Err(refused(
                "verify",
                "Codex did not report a signed-in account. Start again.",
            ));
        }
        Ok(())
    }
}

/// Where Codex keeps the login of an account.
fn login_file(home: &Layout) -> PathBuf {
    home.own.as_ref().unwrap_or(&home.shared).join("auth.json")
}

/// What `path` leads to, also when that is not there yet.
fn real_path(path: &Path, links: usize) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return path.to_owned();
    };
    match std::fs::read_link(path) {
        Ok(target) if links > 0 => real_path(&folder.join(target), links - 1),
        _ => real_path(folder, links).join(name),
    }
}

/// Which login an account uses: the file itself, as two homes can lead to one.
/// It is looked up each time, because links come and go.
pub fn login_key(home: &Layout) -> String {
    format!("codex:{}", real_path(&login_file(home), 40).display())
}

/// Makes the home ready for an app-server that changes the login in it. It
/// blocks, and is done each time: the login may have become a link since.
fn prepare(home: &Layout, signs_out: bool) -> Result<(), String> {
    match home.prepare() {
        Ok(_locks) => {}
        // They keep two accounts from writing one thread. Signing out writes none.
        Err(HomeError::ThreadLocks { .. }) if signs_out => {}
        Err(error) => return Err(error.to_string()),
    }
    // `prepare` looks at this only in a home beside the shared one.
    let login = login_file(home);
    match std::fs::symlink_metadata(&login) {
        Ok(found) if found.is_symlink() => Err(format!(
            "The login of this Codex account, '{}', is a link to another file, so changing it here would change the login of whatever else uses that file. Sign in and out where the file is, or remove the link.",
            login.display()
        )),
        _ => Ok(()),
    }
}

/// Says hello to an app-server.
pub(crate) async fn initialize(client: &Client) -> Result<(), Error> {
    let params = Some(talia_codex::initialize_params());
    client.request("initialize", params).await?;
    client.notify("initialized", None)
}

/// Starts an app-server that only answers, in the account's home.
pub(crate) async fn connect(instance: &Instance, env: &Env) -> Result<Client, String> {
    let prepared = instance.prepare().await;
    prepared.map_err(|error| error.to_string())?;
    let (sender, _) = mpsc::unbounded_channel();
    start(instance, env, sender).map_err(|error| error.to_string())
}

fn start(
    instance: &Instance,
    env: &Env,
    ended: mpsc::UnboundedSender<Value>,
) -> Result<Client, Error> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let command = instance.app_server(cwd, env.uuids.v4());
    let connection = talia_codex_client::spawn(&command)?;
    Ok(Client::open(connection, Arc::new(Ended(ended))))
}

impl CodexSignIn {
    /// Starts an app-server in the account's home.
    async fn open(&self, operation: &'static str) -> Result<Login, Refused> {
        let home = self.instance.home.clone();
        let signs_out = operation == "logout";
        let prepared = tokio::task::spawn_blocking(move || prepare(&home, signs_out)).await;
        let prepared =
            prepared.unwrap_or_else(|_| Err("Could not start Codex. Try again.".to_owned()));
        prepared.map_err(|detail| refused(operation, detail))?;
        let (sender, ended) = mpsc::unbounded_channel();
        let client = start(&self.instance, &self.env, sender).map_err(|_| {
            refused(
                operation,
                "Codex is not installed. Install Codex, then sign in.",
            )
        })?;
        Ok(Login {
            client,
            ended: tokio::sync::Mutex::new(ended),
            progress: Mutex::default(),
        })
    }
}

#[async_trait]
impl SignIn for CodexSignIn {
    async fn methods(&self) -> Result<Vec<Method>, Refused> {
        let method = |id: &str, name: &str, kind| Method {
            id: id.to_owned(),
            account_email: None,
            can_remove: None,
            name: name.to_owned(),
            description: None,
            kind,
        };
        Ok(vec![
            method("chatgpt", "ChatGPT account", "agent"),
            method(API_KEY, "API key", "credentials"),
        ])
    }

    fn default_method(&self) -> Option<&str> {
        Some("chatgpt")
    }

    async fn authenticate(&self, method: &str, attempt: &Attempt) -> Result<(), Refused> {
        let login = self.open("start").await?;
        let steps = async {
            login.initialize("start").await?;
            if method == API_KEY {
                login.with_api_key(attempt).await
            } else {
                login.with_chatgpt(attempt).await
            }
        };
        let result = tokio::select! {
            result = steps => result,
            () = attempt.stopped() => Err(refused("start", "Sign-in was given up.")),
        };
        let Progress { pending, asked } = std::mem::take(&mut *login.progress());
        if let Some(id) = pending {
            let params = Some(json!({ "loginId": id }));
            let cancel = login.client.request("account/login/cancel", params);
            let _ = timeout(&*self.env.clock, CANCEL_TIMEOUT, cancel).await;
        }
        login.client.close().await;
        // However it ended, Codex may have stored another account.
        if asked {
            (self.on_changed)().await;
        }
        result
    }

    async fn logout(&self) -> Result<Option<String>, Refused> {
        let login = self.open("logout").await?;
        let steps = async {
            login.initialize("logout").await?;
            let asked = login.client.request("account/logout", None).await;
            asked.map_err(|_| refused("logout", "Codex could not sign out. Try again."))
        };
        let result = timeout(&*self.env.clock, LOGOUT_TIMEOUT, steps).await;
        login.client.close().await;
        (self.on_changed)().await;
        result.unwrap_or_else(|| {
            Err(refused(
                "logout",
                "Codex did not finish signing out in time.",
            ))
        })?;
        Ok(Some("Signed out of Codex.".to_owned()))
    }
}
