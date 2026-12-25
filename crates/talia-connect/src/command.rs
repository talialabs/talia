//! `talia connect`: signs this machine in, has it linked, says how that is, and
//! lets it go. Upstream: `cli/connect.ts`. The link itself is made by the server,
//! now if it runs, or else when it starts.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hyper::Method;
use serde::Serialize;
use serde_json::Value;
use talia_kernel::Env;
use talia_prims::Random;
use talia_store::{StateDir, is_owner_lock_held};

use crate::files::{FileError, Files, SignedIn, Told, Wish, Word};
use crate::place::{NoPlace, Place};
use crate::service::Service;
use crate::sign_in::{Screen, SignIn, SignInError};
use crate::web::{NoAnswer, Sent, Web};

/// How long linking is waited for; the first time includes a download.
const OPENS: Duration = Duration::from_mins(3);
/// How long the address may take to be known everywhere.
const REACHES: Duration = Duration::from_mins(1);
const AGAIN: Duration = Duration::from_secs(3);
/// How long the server may take to end the tunnel. Longer than it gives its
/// program.
const CLOSES: Duration = Duration::from_secs(30);
const LOOK: Duration = Duration::from_millis(250);
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Signs in and links. Without a browser named, [`Around::browser`].
    Link(Option<Browser>),
    /// Signs in only.
    Login(Option<Browser>),
    Status {
        json: bool,
    },
    /// Ends the link and keeps the sign-in.
    Unlink,
    Logout,
}

/// Which browser approves the sign-in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    /// One that comes back to this machine.
    Here,
    /// One on any device, where a code is typed in.
    Elsewhere,
}

impl Browser {
    /// The one that is likely at hand (`headlessSessionConfig`): over SSH, or
    /// without a terminal, there is nobody at a browser of this machine.
    #[must_use]
    pub fn at_hand(variable: impl Fn(&str) -> Option<String>, terminal: bool) -> Self {
        let remote = ["SSH_CONNECTION", "SSH_TTY"];
        if terminal && !remote.into_iter().any(|name| variable(name).is_some()) {
            Self::Here
        } else {
            Self::Elsewhere
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error(transparent)]
    Place(#[from] NoPlace),
    #[error(transparent)]
    File(#[from] FileError),
    #[error(transparent)]
    Tunnel(#[from] talia_tunnel::FileError),
    #[error(transparent)]
    SignIn(#[from] SignInError),
    #[error("{0}")]
    NoAnswer(#[from] NoAnswer),
    #[error("Could not see whether talia runs: {0}")]
    Owner(#[from] talia_store::Error),
    #[error("Could not read which machine this is: {0}")]
    Environment(String),
    #[error("Could not write the answer: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "This machine has a tunnel of its own, https://{0}, and talia holds one open at a time. \
         Let it go first with `talia tunnel remove`."
    )]
    OwnTunnel(String),
    #[error("{0}")]
    Failed(String),
}

pub struct Around<'a> {
    pub state_dir: PathBuf,
    pub env: Env,
    pub random: Arc<dyn Random>,
    pub variable: &'a (dyn Fn(&str) -> Option<String> + Send + Sync),
    /// The one that is likely at hand.
    pub browser: Browser,
    /// Where the browser comes back to: [`crate::CALLBACK_PORT`], but for tests.
    pub callback_port: u16,
    pub screen: Screen<'a>,
}

impl Around<'_> {
    fn server_runs(&self) -> Result<bool, Refused> {
        // There is no server where there is no folder, and none is made here.
        if !self.state_dir.is_dir() {
            return Ok(false);
        }
        Ok(is_owner_lock_held(&StateDir::new(&self.state_dir))?)
    }

    fn files(&self) -> Files {
        Files::of(&self.state_dir)
    }

    fn sign_in(&self) -> Result<SignIn, Refused> {
        Ok(SignIn {
            web: Web::new(Arc::clone(&self.env.clock))?,
            files: self.files(),
            env: self.env.clone(),
            random: Arc::clone(&self.random),
        })
    }

    async fn wait<T>(&self, most: Duration, found: impl Fn() -> Option<T>) -> Option<T> {
        let clock = Arc::clone(&self.env.clock);
        let end = clock.monotonic() + most;
        loop {
            if let Some(found) = found() {
                return Some(found);
            }
            if clock.monotonic() >= end {
                return None;
            }
            clock.sleep(LOOK).await;
        }
    }

    async fn environment_id(&self) -> Result<String, Refused> {
        let (folder, uuids) = (self.state_dir.clone(), Arc::clone(&self.env.uuids));
        let id = tokio::task::spawn_blocking(move || {
            talia_auth::environment_id(&folder, uuids.as_ref()).map_err(|error| error.to_string())
        });
        let id = id.await.map_err(|error| error.to_string());
        id.and_then(|id| id).map_err(Refused::Environment)
    }
}

/// Does what `command` says; the answer is for the terminal.
///
/// # Errors
/// What stood in the way.
pub async fn run(command: Command, around: &mut Around<'_>) -> Result<String, Refused> {
    match command {
        Command::Login(browser) => {
            let place = Place::read(around.variable)?;
            let browser = browser.unwrap_or(around.browser);
            let signed_in = sign_in(around, &place, browser, true).await?;
            Ok(format!("✓ Signed in{}\n", by(&signed_in)))
        }
        Command::Link(browser) => link(around, browser.unwrap_or(around.browser)).await,
        Command::Status { json } => status(around, json),
        Command::Unlink => leave(around, false).await,
        Command::Logout => leave(around, true).await,
    }
}

fn by(signed_in: &SignedIn) -> String {
    let identity = signed_in.identity.as_deref();
    identity.map_or_else(String::new, |who| format!(" as {who}"))
}

/// The sign-in there is, or another one: `anew` when the person asked for that.
async fn sign_in(
    around: &mut Around<'_>,
    place: &Place,
    browser: Browser,
    anew: bool,
) -> Result<SignedIn, Refused> {
    let sign_in = around.sign_in()?;
    if !anew {
        match sign_in.current(place).await {
            Ok(Some(signed_in)) => return Ok(signed_in),
            Ok(None) => {}
            Err(SignInError::Ended(_)) => {
                (around.screen.say)("The sign-in of this machine has ended. Sign in again.\n");
            }
            Err(error) => return Err(error.into()),
        }
    }
    let signed_in = match browser {
        Browser::Here => {
            let port = around.callback_port;
            sign_in.here(place, port, &mut around.screen).await
        }
        Browser::Elsewhere => sign_in.elsewhere(place, around.screen.say).await,
    };
    Ok(signed_in?)
}

async fn link(around: &mut Around<'_>, browser: Browser) -> Result<String, Refused> {
    let place = Place::read(around.variable)?;
    let own = talia_tunnel::Files::of(&around.state_dir).chosen()?;
    if let Some(own) = own {
        return Err(Refused::OwnTunnel(own.host));
    }
    let signed_in = sign_in(around, &place, browser, false).await?;
    let wish = Wish {
        since: around.env.now().to_string(),
        place,
    };
    let files = around.files();
    files.set_wish(&wish)?;
    let signed = format!("✓ Signed in{}", by(&signed_in));
    if !around.server_runs()? {
        return Ok(format!(
            "{signed}\nThis machine is linked when talia starts. `talia connect status` says how \
             it goes.\n"
        ));
    }
    (around.screen.say)(&format!("{signed}\nLinking this machine ..."));
    let told = around.wait(OPENS, || {
        let ours = |told: &Told| told.wish.as_ref() == Some(&wish.since);
        let told = files.told().filter(ours)?;
        matches!(told.state, Word::Open | Word::Failed).then_some(told)
    });
    match told.await {
        Some(Told {
            state: Word::Open,
            host: Some(host),
            ..
        }) => reached(around, &host, &wish.place).await,
        Some(told) => Err(Refused::Failed(told.why.unwrap_or_default())),
        None => {
            let told = files.told();
            let said = told.as_ref().map_or(NOT_BEGUN, |told| told.state.words());
            let why = told.and_then(|told| told.why);
            let why = why.map_or_else(String::new, |why| format!("\n{why}"));
            Err(Refused::Failed(format!(
                "After {} minutes this machine is not reachable: {said}.{why}\ntalia goes on. \
                 `talia connect status` says how it is.",
                OPENS.as_secs() / 60
            )))
        }
    }
}

const NOT_BEGUN: &str = "talia has not begun; it may be a version without Talia Connect";

/// Goes the way a phone goes, to see whether it ends at this machine.
async fn reached(around: &Around<'_>, host: &str, place: &Place) -> Result<String, Refused> {
    let id = around.environment_id().await?;
    let web = Web::new(Arc::clone(&around.env.clock))?;
    let address = format!("https://{host}/.well-known/t3/environment");
    let clock = &around.env.clock;
    let end = clock.monotonic() + REACHES;
    let open = format!(
        "Open {} on any device and sign in with the same account.",
        place.page
    );
    loop {
        let answer = web.ask(Method::GET, &address, None, Sent::Nothing, PATIENCE);
        let found: Option<Value> = answer.await.ok().and_then(|answer| answer.json());
        let found = found.as_ref().and_then(|found| found.get("environmentId"));
        if found.and_then(Value::as_str) == Some(id.as_str()) {
            return Ok(format!(
                "✓ This machine can be reached from anywhere: https://{host}\n{open}\n"
            ));
        }
        if clock.monotonic() >= end {
            // The name may still be on its way to this machine's resolver.
            return Ok(format!(
                "The tunnel is open, but https://{host} does not lead here yet, as far as this \
                 machine can see. A new name can take some minutes.\n{open}\n"
            ));
        }
        clock.sleep(AGAIN).await;
    }
}

impl Word {
    fn words(self) -> &'static str {
        match self {
            Self::Linking => "it is being linked",
            Self::Opening => "it is linked, and its tunnel is being opened",
            Self::Open => "it can be reached from anywhere",
            Self::Retrying => "it did not work, and talia tries again",
            Self::Failed => "it cannot be reached",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status<'a> {
    /// `talia connect` was run here, and `unlink` was not.
    desired: bool,
    signed_in: bool,
    identity: Option<&'a str>,
    linked: bool,
    revoked: bool,
    service: Option<&'a str>,
    page: Option<&'a str>,
    address: Option<String>,
    server_runs: bool,
    state: Option<Word>,
    why: Option<&'a str>,
    since: Option<&'a str>,
}

fn status(around: &Around<'_>, json: bool) -> Result<String, Refused> {
    let files = around.files();
    let (wish, link, signed_in) = (files.wish()?, files.link()?, files.sign_in()?);
    let runs = around.server_runs()?;
    let told = files.told().filter(|_| runs);
    let host = link.as_ref().map(|link| link.host.as_str());
    let identity = signed_in.as_ref().and_then(|it| it.identity.as_deref());
    let why = told.as_ref().and_then(|told| told.why.as_deref());
    if json {
        let place = wish.as_ref().map(|wish| &wish.place);
        let status = Status {
            desired: wish.is_some(),
            signed_in: signed_in.is_some(),
            identity,
            linked: link.is_some(),
            revoked: link.as_ref().is_some_and(|link| link.revoked),
            service: place.map(|place| place.service.as_str()),
            page: place.map(|place| place.page.as_str()),
            address: host.map(|host| format!("https://{host}")),
            server_runs: runs,
            state: told.as_ref().map(|told| told.state),
            why,
            since: told.as_ref().map(|told| told.since.as_str()),
        };
        return Ok(talia_json::to_string(&status)? + "\n");
    }
    let account = match (&signed_in, identity) {
        (None, _) => "not signed in".to_owned(),
        (Some(_), None) => "signed in".to_owned(),
        (Some(_), Some(who)) => format!("signed in as {who}"),
    };
    let address = host.map_or_else(|| "none".to_owned(), |host| format!("https://{host}"));
    let state = match (&wish, &told) {
        (None, _) if link.is_none() => "not linked. `talia connect` links it".to_owned(),
        (None, _) => "its link is being ended".to_owned(),
        (Some(_), _) if !runs => "talia does not run. It can be reached when it does".to_owned(),
        (Some(_), None) => NOT_BEGUN.to_owned(),
        (Some(_), Some(told)) => format!("{}, since {}", told.state.words(), told.since),
    };
    let why = why.map_or_else(String::new, |why| format!("\n{why}"));
    Ok(format!(
        "Talia Connect\n  Account: {account}\n  Address: {address}\n  This machine: \
         {state}.{why}\n"
    ))
}

const NOT_LINKED: &str = "This machine is not linked.\n";

/// Ends the link here, then in the account, and with `sign_out` the sign-in.
async fn leave(around: &Around<'_>, sign_out: bool) -> Result<String, Refused> {
    let files = around.files();
    // What cannot be read is let go all the same.
    let wish = files.wish();
    let place = match (&wish, files.sign_in()) {
        (Ok(Some(wish)), _) => Some(wish.place.clone()),
        (_, Ok(Some(signed_in))) => Some(signed_in.place),
        _ => Place::read(around.variable).ok(),
    };
    let linked = !matches!((&wish, files.link()), (Ok(None), Ok(None)));
    let signed_in = !matches!(files.sign_in(), Ok(None));
    if !linked && !signed_in {
        return Ok(NOT_LINKED.to_owned());
    }
    // The account can have it still, when the service was not there for the
    // last `unlink`.
    let listed = linked || !sign_out;
    files.forget_wish()?;
    let mut said = String::new();
    let mut open = false;
    if around.server_runs()? {
        let gone = || matches!(files.link(), Ok(None)).then_some(());
        let gone = around.wait(CLOSES, || gone().filter(|()| files.told().is_none()));
        open = gone.await.is_none();
    } else {
        files.forget_link()?;
    }
    if linked && !open {
        said += "✓ This machine can no longer be reached through Talia Connect.\n";
    }

    let taken_out = match &place {
        Some(place) if listed => take_out(around, place).await,
        _ => Ok(false),
    };
    if sign_out {
        files.forget_sign_in()?;
        said += "✓ Signed out on this machine.\n";
    }
    match taken_out {
        Ok(true) => said += "✓ It is taken out of the account.\n",
        Ok(false) if said.is_empty() => said += NOT_LINKED,
        Ok(false) => {}
        Err(why) => {
            let page = place.map_or_else(String::new, |place| format!(" ({})", place.page));
            said += &format!(
                "The account still lists this machine: {why}\nRemove it on the account's \
                 page{page}{}.\n",
                if sign_out {
                    ""
                } else {
                    ", or run `talia connect unlink` again"
                }
            );
        }
    }
    if open {
        return Err(Refused::Failed(
            said + "talia still holds the tunnel open. Restart talia to end it.",
        ));
    }
    Ok(said)
}

/// Takes this machine out of the account; false if it was not in it.
async fn take_out(around: &Around<'_>, place: &Place) -> Result<bool, String> {
    let sign_in = around.sign_in().map_err(|error| error.to_string())?;
    let signed_in = sign_in.current(place).await;
    let signed_in = signed_in.map_err(|error| error.to_string())?;
    let signed_in = signed_in.ok_or("this machine is not signed in.")?;
    let id = around.environment_id().await;
    let id = id.map_err(|error| error.to_string())?;
    let service = Service {
        web: &sign_in.web,
        address: &place.service,
    };
    let taken = service.unlink(&signed_in.access_token, &id).await;
    taken.map_err(|error| error.to_string())
}
