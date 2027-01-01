//! `talia connect`: signs this machine in, has it linked, says how that is, and
//! lets it go. Upstream: `cli/connect.ts`. The link itself is made by the server,
//! which is started in the background when none runs ([`Host`]). Without a
//! sign-in here this machine can ask an account to add it (`requests.rs`).

mod looks;
mod requests;

use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use talia_kernel::Env;
use talia_prims::{DateTimeUtc, Random};
use talia_store::{StateDir, is_owner_lock_held};

use crate::files::{FileError, Files, Link, SignedIn, Told, Wish, Word};
use crate::guide::Section;
use crate::place::{NoPlace, Place};
use crate::reach::{Cause, Reached};
use crate::request::Address;
use crate::service::Service;
use crate::sign_in::{Screen, SignIn, SignInError};
use crate::web::{NoAnswer, Web};
use requests::Shown;

/// How long linking is waited for; the first time includes a download.
const OPENS: Duration = Duration::from_mins(3);
/// How long the server may take to end the tunnel. Longer than it gives its
/// program.
const CLOSES: Duration = Duration::from_secs(30);
const LOOK: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Signs in and links. Without a browser named, [`Around::browser`].
    Link(Option<Browser>),
    /// Asks the account with this address to add this machine.
    Ask {
        address: Address,
        json: bool,
    },
    RequestStatus {
        json: bool,
    },
    RequestCancel {
        json: bool,
    },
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
    /// The one that is likely at hand: over SSH, or without a terminal, there is
    /// nobody at a browser of this machine. Upstream's `headlessSessionConfig`
    /// looks no further. But the terminal of a server in a client says nothing of
    /// SSH, nor does tmux or a console, and an address that comes back to this
    /// machine is a dead end on any other. A code works everywhere.
    #[must_use]
    pub fn at_hand(
        variable: impl Fn(&str) -> Option<String>,
        terminal: bool,
        is_mac: bool,
    ) -> Self {
        let is_set = |name: &&str| variable(name).is_some_and(|value| !value.is_empty());
        let over_ssh = ["SSH_CONNECTION", "SSH_TTY"].iter().any(is_set);
        // What talia and upstream give each terminal. tmux changes the first.
        let of_a_server = variable("TERM_PROGRAM").is_some_and(|name| name == "t3code")
            || is_set(&"T3CODE_THREAD_ID");
        // WSL has no screen of its own, and Windows' browser reaches it.
        let has_screen = is_mac
            || [
                "DISPLAY",
                "WAYLAND_DISPLAY",
                "WSL_DISTRO_NAME",
                "WSL_INTEROP",
            ]
            .iter()
            .any(is_set);
        if terminal && has_screen && !over_ssh && !of_a_server {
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
    /// No server runs for the link, and the service that would be it is there.
    #[error(
        "Service setup failed: {0}\nTalia Connect is on, so this machine is linked as soon as \
         talia runs; `talia connect unlink` turns it off. Repair that, then run `talia connect` \
         again."
    )]
    Stuck(String),
    #[error("{0}")]
    Failed(String),
}

pub type Doing<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What the commands have done on this machine, outside of its data.
pub trait Host: Send + Sync {
    /// Whether whoever runs this may have a server of their own started. Asked
    /// before anything is done for one. The error is for a person.
    fn may_run(&self) -> Result<(), String>;
    /// Has a server run in the background for this data, where none runs.
    fn background(&self) -> Doing<'_, Background>;
    /// Has the program there that holds the tunnel. The error is for a person.
    fn tunnel_program(&self) -> Doing<'_, Result<(), String>>;
}

/// What came of starting a server in the background.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Background {
    /// It runs, or is about to; with what was done for that, in a line.
    Runs(String),
    /// This machine has nothing that would run one.
    Unavailable,
    /// Why there is none, and nothing is left that would run one for this data.
    Failed(String),
    /// Why it does not run, although the service for this data is there: it may
    /// still come up by itself, so nobody should start another one beside it.
    Stuck(String),
}

/// An address as a QR code for a terminal. None for one that is too long.
pub type Draws = fn(&str) -> Option<String>;

pub struct Around<'a> {
    pub host: &'a dyn Host,
    pub state_dir: PathBuf,
    pub env: Env,
    pub random: Arc<dyn Random>,
    pub variable: &'a (dyn Fn(&str) -> Option<String> + Send + Sync),
    /// The one that is likely at hand.
    pub browser: Browser,
    /// Where the browser comes back to: [`crate::CALLBACK_PORT`], but for tests.
    pub callback_port: u16,
    /// What this machine says of itself to the account that it asks.
    pub host_name: String,
    pub version: &'a str,
    pub screen: Screen<'a>,
    /// Draws an address so that a phone's camera takes it in. None where nobody would see it.
    pub draws: Option<Draws>,
    /// Whether somebody watches: a look that `status` waits for is announced then.
    pub is_watched: bool,
}

/// What a server says of itself in `server-runtime.json`, once it is ready.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Running {
    pid: Option<u32>,
    /// Where it is, on this machine.
    origin: Option<String>,
    /// It has a test session instead of a sign-in, and is never linked.
    #[serde(default)]
    test_session: bool,
}

impl Running {
    /// How the link is, if this server said it and not one that was killed.
    fn told(&self, files: &Files) -> Option<Told> {
        files.told().filter(|told| self.said(told))
    }

    fn said(&self, told: &Told) -> bool {
        self.pid.is_none_or(|pid| pid == told.pid)
    }
}

impl Around<'_> {
    /// A killed talia cannot close its tunnel, and nothing that is said or done
    /// here would be true with it.
    async fn end_leftover(&self) {
        if matches!(self.running(), Ok(None)) {
            talia_tunnel::end_leftover(&self.state_dir, Arc::clone(&self.env.clock)).await;
        }
    }

    fn running(&self) -> Result<Option<Running>, Refused> {
        // There is no server where there is no folder, and none is made here.
        if !self.state_dir.is_dir() || !is_owner_lock_held(&StateDir::new(&self.state_dir))? {
            return Ok(None);
        }
        let text = std::fs::read(self.state_dir.join("server-runtime.json"));
        let running = text
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok());
        Ok(Some(running.unwrap_or_default()))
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

    /// The address that this machine has had for a while. Asked for before the server follows
    /// another wish: it makes the link anew for that, mostly with the same address.
    fn known_address(&self) -> Option<String> {
        let link = self.files().link().ok().flatten()?;
        let now = DateTimeUtc::now(self.env.clock.as_ref());
        link.host.clone().filter(|_| looks::is_settled(&link, now))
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
    if matches!(command, Command::Link(_) | Command::Ask { .. }) {
        around.host.may_run().map_err(Refused::Failed)?;
    }
    around.end_leftover().await;
    match command {
        Command::Login(browser) => {
            let place = Place::read(around.variable)?;
            let browser = browser.unwrap_or(around.browser);
            let signed_in = sign_in(around, &place, browser, true).await?;
            let mut said = format!("✓ Signed in{}\n", by(&signed_in));
            let link = around.files().link().ok().flatten();
            if link.is_some_and(|link| is_open_to_another(&link, &signed_in)) {
                said += &format!("{ANOTHERS}\n");
            }
            Ok(said)
        }
        Command::Link(browser) => {
            let had_wish = around.files().standing().wished;
            let known = around.known_address();
            want(around, browser).await?;
            match arrive_from(around, known).await {
                Err(Refused::Stuck(why)) if !had_wish => Err(taken_back(around, &why).await),
                arrived => arrived,
            }
        }
        Command::Ask { address, json } => requests::ask(around, &address, json).await,
        Command::RequestStatus { json } => requests::status(around, json),
        Command::RequestCancel { json } => requests::cancel(around, json).await,
        Command::Status { json } => status(around, json).await,
        Command::Unlink => leave(around, false).await,
        Command::Logout => leave(around, true).await,
    }
}

/// After [`want`], where no server came: this machine would be linked at a time
/// that nobody expects.
async fn taken_back(around: &Around<'_>, why: &str) -> Refused {
    match leave(around, false).await {
        Ok(said) => Refused::Failed(format!(
            "Service setup failed: {why}\nTalia Connect was turned on for this, and is off again. \
             The sign-in stays.\n{said}Repair that, then run `talia connect` again."
        )),
        Err(still) if around.files().standing().wished => {
            (around.screen.say)(&still.to_string());
            Refused::Stuck(why.to_owned())
        }
        // The wish is gone, and what is left of the link is in `still`.
        Err(still) => Refused::Failed(format!("Service setup failed: {why}\n{still}")),
    }
}

const ANOTHERS: &str = "This machine is still linked with another account, whose devices can come \
    in. `talia connect` links it with this one instead, `talia connect unlink` only ends that link.";

fn is_open_to_another(link: &Link, signed_in: &SignedIn) -> bool {
    !link.revoked && link.is_anothers(signed_in)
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

/// The first half of [`Command::Link`]: signs in and writes down that this
/// machine is to be linked.
///
/// # Errors
/// What stood in the way.
pub async fn want(around: &mut Around<'_>, browser: Option<Browser>) -> Result<(), Refused> {
    around.end_leftover().await;
    let browser = browser.unwrap_or(around.browser);
    let place = Place::read(around.variable)?;
    let own = talia_tunnel::Files::of(&around.state_dir).chosen()?;
    if let Some(own) = own {
        return Err(Refused::OwnTunnel(own.host));
    }
    let link = around.files().link().ok().flatten();
    if let Some(link) = link.filter(|link| !link.revoked && link.service != place.service) {
        // Only with the sign-in of there can it be taken out from here.
        let signed_in = around.files().sign_in().ok().flatten();
        let is_there = signed_in.is_some_and(|it| it.place.service == link.service);
        let first = if is_there {
            " To take it out there, run `talia connect unlink` first."
        } else {
            ""
        };
        (around.screen.say)(&format!(
            "This machine is linked through {}. From now on it is through {}, and the account \
             before still lists it.{first}\n",
            link.service, place.service
        ));
    }
    let signed_in = sign_in(around, &place, browser, false).await?;
    let wish = Wish {
        since: around.env.now().to_string(),
        place: Some(place.clone()),
        request: None,
    };
    let files = around.files();
    {
        let _one = files.lock_to_end(around.env.clock.as_ref()).await;
        files.set_wish(&wish)?;
    }
    (around.screen.say)(&format!("✓ Signed in{}", by(&signed_in)));
    Ok(())
}

/// The other half: has a server run that links it, and waits until other devices can reach it.
///
/// # Errors
/// What stood in the way. An address that is only too new to be known everywhere does not.
pub async fn arrive(around: &mut Around<'_>) -> Result<String, Refused> {
    let known = around.known_address();
    arrive_from(around, known).await
}

/// [`arrive`], where the address `known` is not new.
async fn arrive_from(around: &mut Around<'_>, known: Option<String>) -> Result<String, Refused> {
    let files = around.files();
    let Some(wish) = files.wish()? else {
        return Err(Refused::Failed(ENDED_MEANWHILE.to_owned()));
    };
    let place = match &wish.place {
        Some(place) => place.clone(),
        None => Place::read(around.variable)?,
    };
    match around.running()? {
        None => {
            let missing = match around.host.background().await {
                Background::Runs(how) => {
                    (around.screen.say)(&how);
                    None
                }
                Background::Unavailable => Some("Background service unavailable.".to_owned()),
                Background::Failed(why) => Some(format!("Service setup failed: {why}")),
                Background::Stuck(why) => return Err(Refused::Stuck(why)),
            };
            if let Some(why) = missing {
                return Ok(format!(
                    "{why}\nKeep this command running: `talia serve`\nThis machine is linked \
                     when talia starts. `talia connect status` says how it goes.\n"
                ));
            }
        }
        Some(Running {
            test_session: true, ..
        }) => return Ok(format!("{TEST_SESSION}\n")),
        Some(_) => {}
    }
    (around.screen.say)("Linking this machine ...");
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
        }) => {
            (around.screen.say)("Checking whether other devices can reach it ...");
            let is_new = known.as_ref() != Some(&host);
            looks::reached(around, &host, is_new, &place).await
        }
        Some(told) => {
            let why = told.why.unwrap_or_default();
            Err(Refused::Failed(format!(
                "{why}\n{}",
                Section::Stages.more()
            )))
        }
        None => {
            let told = files.told();
            let said = told.as_ref().map_or(NOT_BEGUN, |told| told.state.words());
            let why = told.and_then(|told| told.why);
            let why = why.map_or_else(String::new, |why| format!("\n{why}"));
            Err(Refused::Failed(format!(
                "After {} minutes this machine is not reachable: {said}.{why}\ntalia goes on. \
                 `talia connect status` says how it is.\n{}",
                OPENS.as_secs() / 60,
                Section::Stages.more()
            )))
        }
    }
}

const ENDED_MEANWHILE: &str = "The link of this machine was ended meanwhile.";
const TEST_SESSION: &str = "The talia that runs has a test session instead of a sign-in, so it is \
    not linked. One without it is.";
const NOT_BEGUN: &str = "talia has not begun; it may be a version without Talia Connect";

/// For a phone: the page's address and nothing else. Whoever sees it has to sign in all the same.
fn scan(page: &str, draws: Option<Draws>) -> String {
    let drawn = draws.and_then(|draw| draw(page));
    drawn.map_or_else(String::new, |drawn| {
        format!("Or scan this with your phone. It opens that page, where you sign in:\n\n{drawn}\n")
    })
}

impl Word {
    fn words(self) -> &'static str {
        match self {
            Self::Linking => "it is being linked",
            Self::Opening => "it is linked, and its tunnel is being opened",
            Self::Open => "its tunnel is open",
            Self::Linked => "it is linked without a tunnel, so nobody can reach it that way",
            Self::Retrying => "it did not work, and talia tries again",
            Self::Failed => "it cannot be reached",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status<'a> {
    /// `talia connect` was run here or an app linked it, and `unlink` was not.
    desired: bool,
    /// An app did, so this machine need not be signed in.
    by_app: bool,
    /// This machine had asked for it, and need not be signed in either.
    by_request: bool,
    signed_in: bool,
    identity: Option<&'a str>,
    linked: bool,
    revoked: bool,
    /// The link is with another account than the one that is signed in.
    other_account: bool,
    service: Option<&'a str>,
    page: Option<&'a str>,
    address: Option<String>,
    server_runs: bool,
    state: Option<Word>,
    why: Option<&'a str>,
    since: Option<&'a str>,
    /// What it asks an account for and has no answer to yet.
    request: Option<Shown<'a>>,
    /// What the server found that runs, asked now. Null where there is nothing to look at, or no
    /// answer.
    reachability: Option<&'a Reached>,
    /// The devices that are let in although Talia Connect is out.
    let_in_without_connect: Vec<LetIn<'a>>,
    /// The devices of the account get in on the local network without the tunnel.
    account_devices_at_home: bool,
}

#[derive(Serialize)]
struct LetIn<'a> {
    device: &'a str,
    /// At most.
    until: DateTimeUtc,
}

/// What `status` says of the devices that this machine lets in by itself.
fn let_in_words(let_in: &[(String, DateTimeUtc)]) -> String {
    if let_in.is_empty() {
        return String::new();
    }
    let each = let_in.iter().map(|(device, until)| {
        let device = if device.is_empty() {
            "a device"
        } else {
            device
        };
        format!("\n    {device}, until {until} at the latest")
    });
    format!(
        "\n  Talia Connect cannot be reached. These devices were let in by it before, and this \
         machine lets them in by itself:{}",
        each.collect::<String>()
    )
}

/// Where the switch "Local network access" of the app is on.
const AT_HOME: &str = "\n  Local network access: on. A server that was started without --host and \
    --lan lets the devices of the account in at its port on each private network, without the \
    tunnel. The switch in the app's settings (Sharing & access) turns it off, and so does `talia \
    connect unlink`";

async fn status(around: &Around<'_>, json: bool) -> Result<String, Refused> {
    let files = around.files();
    let (wish, link, signed_in) = (files.wish()?, files.link()?, files.sign_in()?);
    let running = around.running()?;
    let told = running.as_ref().and_then(|running| running.told(&files));
    // Without a tunnel the state says all there is, and so it does where talia does not follow.
    let has_way = |told: &Told| told.state != Word::Linked;
    let is_asked = wish.is_some() && told.as_ref().is_some_and(has_way);
    let found = match running
        .as_ref()
        .filter(|running| is_asked && !running.test_session)
    {
        Some(running) => {
            if around.is_watched && !json {
                (around.screen.say)("Checking whether other devices can reach this machine ...");
            }
            looks::look(around, running).await
        }
        None => None,
    };
    let host = link.as_ref().and_then(|link| link.host.as_deref());
    let brought = wish.as_ref().filter(|wish| wish.place.is_none());
    let by_request = brought.is_some_and(|wish| wish.request.is_some());
    let by_app = brought.is_some() && !by_request;
    let now = DateTimeUtc::now(around.env.clock.as_ref());
    let request = files.open_request()?;
    let request = request.filter(|request| !request.is_over(now));
    let identity = signed_in.as_ref().and_then(|it| it.identity.as_deref());
    let why = told.as_ref().and_then(|told| told.why.as_deref());
    let let_in = match running.is_some() && link.as_ref().is_some_and(|link| !link.revoked) {
        true => looks::let_in(around).await,
        false => Vec::new(),
    };
    // What cannot be read lets nobody in.
    let at_home = files.is_at_home().unwrap_or(false);
    let other_account = link
        .as_ref()
        .zip(signed_in.as_ref())
        .is_some_and(|(link, signed_in)| is_open_to_another(link, signed_in));
    if json {
        let place = place_of(around, wish.as_ref(), link.as_ref(), signed_in.as_ref());
        let place = place.filter(|_| wish.is_some());
        let service = place.as_ref().map(|place| place.service.as_str());
        let its = link.as_ref().filter(|_| brought.is_some());
        let status = Status {
            desired: wish.is_some(),
            by_app,
            by_request,
            signed_in: signed_in.is_some(),
            identity,
            linked: link.is_some(),
            revoked: link.as_ref().is_some_and(|link| link.revoked),
            other_account,
            service: its.map(|link| link.service.as_str()).or(service),
            page: place.as_ref().map(|place| place.page.as_str()),
            address: host.map(|host| format!("https://{host}")),
            server_runs: running.is_some(),
            state: told.as_ref().map(|told| told.state),
            why,
            since: told.as_ref().map(|told| told.since.as_str()),
            request: request.as_ref().map(Shown::of),
            reachability: found.as_ref(),
            let_in_without_connect: { let_in.iter() }
                .map(|(device, until)| LetIn {
                    device,
                    until: *until,
                })
                .collect(),
            account_devices_at_home: at_home,
        };
        return Ok(talia_json::to_string(&status)? + "\n");
    }
    let account = match (&signed_in, identity) {
        (None, _) if by_app => {
            "not signed in here, which a machine that an app linked need not be".to_owned()
        }
        (None, _) if by_request => {
            "not signed in here, which a machine that asked to be linked need not be".to_owned()
        }
        (None, _) => "not signed in".to_owned(),
        (Some(_), None) => "signed in".to_owned(),
        (Some(_), Some(who)) => format!("signed in as {who}"),
    };
    let address = host.map_or_else(|| "none".to_owned(), |host| format!("https://{host}"));
    let state = match (&wish, &told) {
        (None, None) if link.is_none() => "not linked. `talia connect` links it".to_owned(),
        (None, _) => "its link is being ended".to_owned(),
        (Some(_), None) if link.as_ref().is_some_and(|link| link.revoked) => {
            "it was taken out of the account. `talia connect` links it again".to_owned()
        }
        (Some(_), None) if running.is_none() => {
            "talia does not run. It can be reached when it does".to_owned()
        }
        (Some(_), None) if running.is_some_and(|running| running.test_session) => {
            TEST_SESSION.to_owned()
        }
        (Some(_), None) => NOT_BEGUN.to_owned(),
        (Some(_), Some(told)) => format!("{}, since {}", told.state.words(), told.since),
    };
    let why = why.map_or_else(String::new, |why| format!("\n{why}"));
    let fails = |told: &Told| matches!(told.state, Word::Failed | Word::Retrying);
    // Before the tunnel is there the state says that it is not, and why.
    let is_open = told.as_ref().is_some_and(|told| told.state == Word::Open);
    let only_missing = |found: &Reached| {
        let missing = [Cause::NotLinked, Cause::ConnectorNotRunning];
        matches!(found, Reached::Unreachable { cause, .. } if missing.contains(cause))
    };
    let says = is_asked && (is_open || found.as_ref().is_some_and(|found| !only_missing(found)));
    let look = if says {
        format!("\n\n{}", looks::of_status(found))
    } else {
        String::new()
    };
    let more = if look.is_empty() && wish.is_some() && told.as_ref().is_some_and(fails) {
        format!("\n{}", Section::Stages.more())
    } else {
        String::new()
    };
    let whose = if other_account {
        format!("\n{ANOTHERS}")
    } else {
        String::new()
    };
    let asks = request.map_or_else(String::new, |request| {
        format!(
            "\n  Request: this machine asks to join the account for {}, until {}. Code: {}\n  \
             `talia connect request status` says how that stands",
            request.masked_address,
            request.expires_at,
            request.code()
        )
    });
    let let_in = let_in_words(&let_in);
    let at_home = if at_home { AT_HOME } else { "" };
    Ok(format!(
        "Talia Connect\n  Account: {account}\n  Address: {address}\n  This machine: \
         {state}.{why}{more}{whose}{asks}{at_home}{let_in}{look}\n"
    ))
}

/// Where the account of the link is. A link that an app brought names its service
/// but no page: that of the sign-in is known, and that of this talia.
fn place_of(
    around: &Around<'_>,
    wish: Option<&Wish>,
    link: Option<&Link>,
    signed_in: Option<&SignedIn>,
) -> Option<Place> {
    if let Some(place) = wish.and_then(|wish| wish.place.as_ref()) {
        return Some(place.clone());
    }
    let is_its = |place: &Place| link.is_some_and(|link| link.service == place.service);
    let signed_in = signed_in.map(|signed_in| &signed_in.place);
    // Without a link the service is asked all the same, should the last `unlink`
    // not have reached it.
    let there = signed_in.filter(|place| link.is_none() || is_its(place));
    let own = || Place::read(around.variable).ok().filter(is_its);
    there.cloned().or_else(own)
}

const NOT_LINKED: &str = "This machine is not linked.\n";
const NOT_SIGNED_IN: &str = "this machine is not signed in.";

const LINKED_AGAIN: &str = "The link was ended, and meanwhile this machine was linked again, so it \
    can be reached. `talia connect unlink` ends that link too.";

/// What came of the end of a link while a server runs.
enum End {
    Closed,
    /// By an app, or another `talia connect`.
    LinkedAgain,
}

/// Ends the link here, then in the account, and with `sign_out` the sign-in.
async fn leave(around: &Around<'_>, sign_out: bool) -> Result<String, Refused> {
    let files = around.files();
    if !around.state_dir.is_dir() {
        return Ok(NOT_LINKED.to_owned());
    }
    // Whatever is found here is from before this end, and nothing from before it
    // is linked any more: also not what an app has brought and waits.
    let one = files.lock_to_end(around.env.clock.as_ref()).await;
    let told = files.told();
    // What cannot be read is let go all the same.
    let wish = files.wish();
    let link = files.link();
    let place = place_of(
        around,
        wish.as_ref().ok().and_then(Option::as_ref),
        link.as_ref().ok().and_then(Option::as_ref),
        files.sign_in().ok().flatten().as_ref(),
    );
    let signed_in = !matches!(files.sign_in(), Ok(None));
    let request = files.open_request().ok().flatten();
    files.forget_wish()?;
    let forgotten = files.forget_request();
    let counted = files.count_end();
    // That a wish is gone is seen without it, and that a request is.
    if matches!(wish, Ok(None)) || forgotten.is_err() {
        counted?;
    }
    files.forget_preferences()?;
    // Asked only now: a server that has started before the wish was gone may have
    // lent the tunnel already, and one that starts later finds no wish.
    let running = around.running();
    let none_follows = match &running {
        Ok(running) => running.as_ref().is_none_or(|it| it.test_session),
        Err(_) => false,
    };
    // Before the lock goes: a server that starts while the service is asked below
    // may link this machine anew, and that link is not the one that ends here.
    let link_ended = match none_follows {
        true => files.forget_link(),
        false => Ok(()),
    };
    drop(one);
    let running = running?;
    // The server says how it is until all of a link has ended.
    let told = told.filter(|told| running.as_ref().is_some_and(|it| it.said(told)));
    let linked = !matches!((&wish, &link), (Ok(None), Ok(None))) || told.is_some();
    let mut said = match &request {
        Some(request) => requests::withdraw(around, request).await,
        None => String::new(),
    };
    let withdrawn = said.clone();
    if !linked && !signed_in {
        // Nobody had signed in here, so `logout` has nothing to say of that.
        if !matches!(files.wish(), Ok(None)) {
            return linked_again(&files, false, withdrawn);
        }
        said += if said.is_empty() { NOT_LINKED } else { "" };
        return Ok(said);
    }
    let mut open = false;
    match running {
        Some(running) if !running.test_session => {
            let ended = around.wait(CLOSES, || {
                if !matches!(files.wish(), Ok(None)) {
                    return Some(End::LinkedAgain);
                }
                let gone = matches!(files.link(), Ok(None)) && files.told().is_none();
                gone.then_some(End::Closed)
            });
            match ended.await {
                Some(End::Closed) => {}
                // What the account has now is that link, and stays.
                Some(End::LinkedAgain) => return linked_again(&files, sign_out, withdrawn),
                None => open = true,
            }
        }
        _ => {
            link_ended?;
            if !matches!(files.wish(), Ok(None)) {
                return linked_again(&files, sign_out, withdrawn);
            }
        }
    }
    if linked && !open {
        said += "✓ This machine can no longer be reached through Talia Connect.\n";
    }

    // Also when it is not linked here: the account has it still when the
    // service was not there for the last `unlink`.
    let taken_out = match &place {
        Some(place) => take_out(around, place).await,
        None => Err(NOT_SIGNED_IN.to_owned()),
    };
    let taken_out = match taken_out {
        Ok(None) => return linked_again(&files, sign_out, withdrawn),
        Ok(Some(taken)) => Ok(taken),
        Err(why) => Err(why),
    };
    let has_sign_in = matches!(files.sign_in(), Ok(Some(_)));
    // The link that ends may be with another service, whose page is not known.
    let is_its = |place: &Place| !matches!(&link, Ok(Some(link)) if link.service != place.service);
    let page = place.filter(is_its);
    let page = page.map_or_else(String::new, |place| format!(", {}", place.page));
    let whose = files.sign_in().ok().flatten();
    if sign_out {
        files.forget_sign_in()?;
        said += "✓ Signed out on this machine.\n";
    }
    match (taken_out, link) {
        (Ok(true), _) => said += "✓ It is taken out of the account.\n",
        // Somebody took it out before, or it is in another account.
        (Ok(false), Ok(Some(Link { revoked: false, .. }))) => {
            let who = whose.and_then(|signed_in| signed_in.identity);
            let who = who.map_or_else(String::new, |who| format!(" of {who}"));
            said += &format!(
                "The account{who} does not have this machine. If another one lists it, remove it \
                 there, on the account's page{page}.\n"
            );
        }
        (Ok(false), _) if said.is_empty() => said += NOT_LINKED,
        (Ok(false), _) => {}
        (Err(why), _) => {
            let lists = if linked {
                "still lists"
            } else {
                "may still list"
            };
            let again = if sign_out {
                ""
            } else if !has_sign_in {
                ", or run `talia connect login` and then `talia connect unlink`"
            } else {
                ", or run `talia connect unlink` again"
            };
            said += &format!(
                "The account {lists} this machine: {why}\nRemove it on the account's \
                 page{page}{again}.\n"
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

/// The end was heard, and is not the last word. `said`: what came of a request that ended too.
fn linked_again(files: &Files, sign_out: bool, mut said: String) -> Result<String, Refused> {
    if sign_out {
        files.forget_sign_in()?;
        said += "✓ Signed out on this machine.\n";
    }
    Err(Refused::Failed(said + LINKED_AGAIN))
}

/// Takes this machine out of the account; false if it was not in it. None if it
/// was linked again since: at the service that is the same link.
async fn take_out(around: &Around<'_>, place: &Place) -> Result<Option<bool>, String> {
    let sign_in = around.sign_in().map_err(|error| error.to_string())?;
    let signed_in = sign_in.current(place).await;
    let signed_in = signed_in.map_err(|error| error.to_string())?;
    let signed_in = signed_in.ok_or(NOT_SIGNED_IN)?;
    let id = around.environment_id().await;
    let id = id.map_err(|error| error.to_string())?;
    let service = Service {
        web: &sign_in.web,
        address: &place.service,
    };
    if !matches!(around.files().wish(), Ok(None)) {
        return Ok(None);
    }
    let taken = service.unlink(&signed_in.access_token, &id).await;
    taken.map(Some).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_is_led_to_the_page_only_where_somebody_sees_it() {
        let page = "https://page.example";
        assert_eq!(scan(page, None), "");
        assert_eq!(scan(page, Some(|_| None)), "");
        let said = scan(page, Some(|address| Some(format!("<{address}>"))));
        assert_eq!(
            said,
            "Or scan this with your phone. It opens that page, where you sign in:\n\n\
             <https://page.example>\n"
        );
    }
}
