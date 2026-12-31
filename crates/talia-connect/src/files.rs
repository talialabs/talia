//! What talia keeps of the link, in its state directory. The secrets lie among
//! the server's secrets, which no file view of a client opens.
//!
//! Upstream keeps every value of the link in a file of its own and has to undo
//! half a link; here the link is one file, so it is there or it is not.
//!
//! `talia connect` writes the wish and the sign-in. The server makes the link of
//! it and says how that goes. While it runs, nobody else changes the link. A
//! link that an app brings gets a wish too, so that one file says whether this
//! machine is to be linked, whoever linked it.

use std::fs::File;
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, FileExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use talia_prims::{Clock, DateTimeUtc, Random};
use tempfile::NamedTempFile;
use tokio::sync::watch;

use crate::jwt::SigningKey;
use crate::place::Place;
use crate::request::HostRequest;
use crate::uptime::History;

const SECRETS: &str = "secrets";
const LINK: &str = "connect-link.bin";
const KEY: &str = "connect-key.bin";
const SIGN_IN: &str = "connect-sign-in.bin";
/// The run token of the tunnel, alone in its file: `cloudflared` reads it.
const TUNNEL: &str = "connect-tunnel-token.bin";
/// What this machine asked an account for.
const REQUEST: &str = "connect-request.bin";
/// How often a link was ended here. Who changes the wish or what goes with it
/// locks this file.
const ENDS: &str = "ends";
/// How long an end waits for whoever has that lock, and how often it looks.
const LOCKED: Duration = Duration::from_secs(5);
const LOCK_LOOK: Duration = Duration::from_millis(50);
/// When this machine was on.
const UPTIME: &str = "uptime.json";
/// For whom the port at home is open. Without it, it is shut.
const AT_HOME: &str = "devices-at-home.json";
/// What is not secret.
const FOLDER: &str = "connect";
/// A marker only matters while its note passes the time check, some minutes.
const MARKER_AGE: Duration = Duration::from_hours(24);

/// A file of the link that could not be read or written. Names the file, never
/// what is in it.
#[derive(Debug, thiserror::Error)]
#[error("{path}: {why}")]
pub struct FileError {
    path: PathBuf,
    why: String,
    /// It was read, and what is in it makes no sense.
    pub(crate) damaged: bool,
}

fn failed(path: &Path) -> impl Fn(io::Error) -> FileError + '_ {
    |error| FileError {
        path: path.to_owned(),
        why: error.to_string(),
        damaged: false,
    }
}

/// The link between this server and an account. No `Debug`: it holds secrets.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    /// Where the account service is.
    pub service: String,
    /// The name the service signs with, without a slash at its end.
    pub issuer: String,
    /// The account.
    pub user: String,
    /// What this server shows the service.
    pub credential: String,
    /// The key the service signs with, as PEM.
    pub service_key: String,
    /// The name of this server on the internet. An app does not say it, so
    /// after a link from there the service is asked first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// None when the link is only there to tell the account what agents do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tunnel: Option<Tunnel>,
    /// Of the [`Wish`] it was made for.
    pub wish: String,
    /// The service no longer knows it: the machine was taken out of the
    /// account. Kept, as a wrong clock can look the same.
    #[serde(default)]
    pub revoked: bool,
}

impl Link {
    /// Whether it is with another account than `signed_in`.
    #[must_use]
    pub fn is_anothers(&self, signed_in: &SignedIn) -> bool {
        let user = signed_in.user.as_ref();
        self.service != signed_in.place.service || user.is_some_and(|user| *user != self.user)
    }
}

/// The tunnel the service gave. Its run token is in [`Files::tunnel_token`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tunnel {
    /// Empty until the service has named it.
    pub id: String,
    /// The port of this server that it leads to.
    pub port: u16,
    /// When it was given.
    pub since: String,
}

/// That this server is to be linked: what `talia connect` says to it, or what
/// remains of it when an app brought the link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wish {
    /// When it was said. Saying it again is another wish.
    pub since: String,
    /// None when an app brought the link. Then this machine need not be signed
    /// in, and makes no other link by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// Which request of this machine got the yes that the link was made with.
    /// Such a link is otherwise as one that an app brought.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// What a person chose about the link. Goes with it when it is ended.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    /// The account is told what the agents do.
    pub publish_agent_activity: bool,
    /// The service keeps webhooks for this machine while it is off.
    pub hold_webhooks_while_offline: bool,
}

/// The account whose devices reach this machine at home without the tunnel (`home.rs`). Not one of the
/// [`Preferences`]: it is for this account and no other.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AtHome {
    user: String,
}

/// The sign-in of this machine. No `Debug`: it holds secrets.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignedIn {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_epoch_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// The account, as the service names it. Only tells one from another here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Where it is good. A token goes nowhere else.
    pub place: Place,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Word {
    /// The service is asked for a link.
    Linking,
    /// There is a link, and its tunnel is being opened.
    Opening,
    Open,
    /// There is a link without a tunnel.
    Linked,
    /// It did not work, and the server tries again.
    Retrying,
    /// It did not work, and only a person can change that.
    Failed,
}

/// How the link is, as the server says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Told {
    /// Of the server.
    pub pid: u32,
    /// Of the [`Wish`]; none when it only ends what is left of a link.
    #[serde(default)]
    pub wish: Option<String>,
    pub state: Word,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Since when it is so.
    pub since: String,
}

/// Which kind of note a marker is for; the names are upstream's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Note {
    Mint,
    Health,
}

impl Note {
    fn prefixes(self) -> [&'static str; 2] {
        match self {
            Self::Mint => ["cloud-mint-jti-", "cloud-mint-nonce-"],
            Self::Health => ["cloud-health-jti-", "cloud-health-nonce-"],
        }
    }
}

/// Whether the account can reach this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    /// It is to be reached, and nobody took it out of the account.
    pub enabled: bool,
    pub revoked: bool,
    /// The same as `enabled`, also for a link without a tunnel, which an app made.
    pub wished: bool,
    /// It asked an account to add it, and a yes would still link it.
    pub asks: bool,
}

#[derive(Clone, Debug)]
pub struct Files {
    state_dir: PathBuf,
    /// Marked when this one or a clone of it writes or removes the link, and
    /// when the keeper sees the user's own tunnel come or go.
    links: Arc<watch::Sender<()>>,
    /// Whether the port at home stays shut although its file, which could not be removed, says that it
    /// is to be open. Until that is gone, somebody turns it on again, or the server starts again.
    held_shut: Arc<Mutex<bool>>,
}

impl Files {
    #[must_use]
    pub fn of(state_dir: &Path) -> Self {
        Self {
            state_dir: state_dir.to_owned(),
            links: Arc::default(),
            held_shut: Arc::default(),
        }
    }

    /// Changes when the tunnel of the link may be another one, or closed.
    pub(crate) fn link_changes(&self) -> watch::Receiver<()> {
        self.links.subscribe()
    }

    pub(crate) fn link_changed(&self) {
        self.links.send_replace(());
    }

    /// Whether there is a tunnel of the user's own: it goes first, and the one of
    /// the link is closed. A setting that cannot be read is none.
    pub(crate) fn has_own_tunnel(&self) -> bool {
        let own = talia_tunnel::Files::of(&self.state_dir).chosen();
        own.ok().flatten().is_some()
    }

    fn secret(&self, name: &str) -> PathBuf {
        self.state_dir.join(SECRETS).join(name)
    }

    fn open(&self, name: &str) -> PathBuf {
        self.state_dir.join(FOLDER).join(name)
    }

    /// The link, if this server has one.
    ///
    /// # Errors
    /// When there is one that cannot be read.
    pub fn link(&self) -> Result<Option<Link>, FileError> {
        read(&self.secret(LINK))
    }

    /// How the link is, for `talia status` (`connectEnabled` in `cli/up.ts`). A
    /// file that cannot be read says nothing: `talia connect status` names it.
    #[must_use]
    pub fn standing(&self) -> Standing {
        let link = self.link().ok().flatten();
        let revoked = link.as_ref().is_some_and(|link| link.revoked);
        let has_tunnel = link.is_some_and(|link| link.tunnel.is_some());
        let wish = self.wish().ok().flatten();
        let wished = wish.is_some() && !revoked;
        // A link that `talia connect` makes always has a tunnel.
        let wanted = wish.is_some_and(|wish| wish.place.is_some() || has_tunnel);
        Standing {
            enabled: wanted && !revoked,
            revoked,
            wished,
            asks: self.open_request().ok().flatten().is_some(),
        }
    }

    /// Takes the place of the link there was.
    ///
    /// # Errors
    /// When it cannot be written; the link there was is still there then.
    pub fn set_link(&self, link: &Link) -> Result<(), FileError> {
        write_json(&self.secret(LINK), link)?;
        self.link_changed();
        Ok(())
    }

    /// The token first: a link without it is given a new one.
    pub(crate) fn set_link_and_token(&self, link: &Link, token: &str) -> Result<(), FileError> {
        write(&self.tunnel_token(), format!("{token}\n").as_bytes(), true)?;
        self.set_link(link)
    }

    /// Whether the run token that is kept is `token`.
    pub(crate) fn holds_token(&self, token: &str) -> bool {
        let held = std::fs::read_to_string(self.tunnel_token());
        held.is_ok_and(|held| held.trim_end() == token)
    }

    /// The link first, so that nothing starts with a token that is going.
    pub(crate) fn forget_link(&self) -> Result<(), FileError> {
        self.make_room()?;
        self.forget_preferences()
    }

    /// Whether anything is left of a link, readable or not.
    pub(crate) fn has_remains(&self) -> bool {
        let is_there = |path: PathBuf| path.try_exists().unwrap_or(true);
        is_there(self.secret(LINK)) || is_there(self.tunnel_token())
    }

    /// For a link that takes the place of this one: what a person chose stays.
    pub(crate) fn make_room(&self) -> Result<(), FileError> {
        forget_for_good(&self.secret(LINK))?;
        self.link_changed();
        forget_for_good(&self.tunnel_token())
    }

    pub(crate) fn preferences(&self) -> Result<Preferences, FileError> {
        Ok(read(&self.open("preferences.json"))?.unwrap_or_default())
    }

    pub(crate) fn set_preferences(&self, preferences: Preferences) -> Result<(), FileError> {
        write_json(&self.open("preferences.json"), &preferences)
    }

    pub(crate) fn forget_preferences(&self) -> Result<(), FileError> {
        // First: this one lets somebody in.
        let shut = self.forget_at_home();
        forget(&self.open("preferences.json"))?;
        shut
    }

    fn held_shut(&self) -> MutexGuard<'_, bool> {
        { self.held_shut.lock() }.unwrap_or_else(PoisonError::into_inner)
    }

    fn forget_at_home(&self) -> Result<(), FileError> {
        let mut held_shut = self.held_shut();
        let path = self.open(AT_HOME);
        if path.try_exists().is_ok_and(|is_there| !is_there) {
            *held_shut = false;
            return Ok(());
        }
        let gone = forget_for_good(&path);
        let was_held = std::mem::replace(&mut *held_shut, gone.is_err());
        // Whoever follows the files tries this again: the same failure is no change.
        if gone.is_ok() || !was_held {
            self.link_changed();
        }
        gone
    }

    /// Whether the devices of the account that this machine is in are to be let in at home.
    pub(crate) fn is_at_home(&self) -> Result<bool, FileError> {
        if *self.held_shut() {
            return Ok(false);
        }
        let Some(home) = read::<AtHome>(&self.open(AT_HOME))? else {
            return Ok(false);
        };
        // An end takes the wish away first.
        let link = self.link()?.filter(|link| link.user == home.user);
        let is_reached = link.is_some_and(|link| link.tunnel.is_some() && !link.revoked);
        Ok(is_reached && self.wish()?.is_some())
    }

    /// The same, and once the machine is in no account, was taken out of it or is in another one, it is over:
    /// it does not come back with the next link.
    pub(crate) fn settle_at_home(&self) -> Result<bool, FileError> {
        if self.is_at_home()? {
            return Ok(true);
        }
        if *self.held_shut() {
            return self.forget_at_home().map(|()| false);
        }
        let Some(home) = read::<AtHome>(&self.open(AT_HOME))? else {
            return Ok(false);
        };
        if { self.link()? }.is_none_or(|link| link.revoked || link.user != home.user) {
            self.forget_at_home()?;
        }
        Ok(false)
    }

    /// For the account of the link there is. False without one that has a tunnel, when it is turned
    /// on.
    pub(crate) fn set_at_home(&self, on: bool) -> Result<bool, FileError> {
        if !on {
            return self.forget_at_home().map(|()| true);
        }
        let link = { self.link()? }.filter(|link| link.tunnel.is_some() && !link.revoked);
        let Some(link) = link else {
            return Ok(false);
        };
        let mut held_shut = self.held_shut();
        write_json(&self.open(AT_HOME), &AtHome { user: link.user })?;
        *held_shut = false;
        self.link_changed();
        Ok(true)
    }

    /// What is in the link makes no sense.
    pub(crate) fn unreadable(&self, why: &impl std::fmt::Display) -> FileError {
        FileError {
            path: self.secret(LINK),
            why: why.to_string(),
            damaged: true,
        }
    }

    #[must_use]
    pub fn tunnel_token(&self) -> PathBuf {
        self.secret(TUNNEL)
    }

    /// Whether this server is to be linked.
    ///
    /// # Errors
    /// When there is a wish that cannot be read.
    pub fn wish(&self) -> Result<Option<Wish>, FileError> {
        read(&self.open("wanted.json"))
    }

    pub(crate) fn set_wish(&self, wish: &Wish) -> Result<(), FileError> {
        write_json(&self.open("wanted.json"), wish)
    }

    pub(crate) fn forget_wish(&self) -> Result<(), FileError> {
        forget_for_good(&self.open("wanted.json"))
    }

    /// Whether an account has this machine, as far as it is known here.
    pub(crate) fn is_linked(&self) -> Result<bool, FileError> {
        let link = match self.link() {
            Err(error) if error.damaged => None,
            link => link?,
        };
        Ok(link.is_some_and(|link| !link.revoked) && self.wish()?.is_some())
    }

    /// The last request of this machine, unless there was an end since. One that
    /// cannot be understood is none, so that another can take its place.
    pub(crate) fn request(&self) -> Result<Option<HostRequest>, FileError> {
        let request: Option<HostRequest> = match read(&self.secret(REQUEST)) {
            Err(error) if error.damaged => None,
            request => request?,
        };
        let Some(request) = request else {
            return Ok(None);
        };
        let is_wished = request.wish.is_none() || !matches!(self.wish(), Ok(None));
        Ok((is_wished && request.ends == self.ends()?).then_some(request))
    }

    /// The one that may still become a link.
    pub(crate) fn open_request(&self) -> Result<Option<HostRequest>, FileError> {
        Ok(self.request()?.filter(|request| request.status.is_open()))
    }

    /// Under [`Self::lock_wish`].
    pub(crate) fn set_request(&self, request: &HostRequest) -> Result<(), FileError> {
        write_json(&self.secret(REQUEST), request)
    }

    pub(crate) fn forget_request(&self) -> Result<(), FileError> {
        forget_for_good(&self.secret(REQUEST))
    }

    /// Does `change` if `id` is still the open request. That one as it is then.
    pub(crate) fn change_request(
        &self,
        id: &str,
        change: impl FnOnce(&mut HostRequest),
    ) -> Result<Option<HostRequest>, FileError> {
        let _one = self.lock_wish()?;
        let Some(was) = self.open_request()?.filter(|request| request.id == id) else {
            return Ok(None);
        };
        let mut request = was.clone();
        change(&mut request);
        if request != was {
            self.set_request(&request)?;
        }
        Ok(Some(request))
    }

    /// Two `talia connect --for` take turns.
    pub(crate) fn lock_asking(&self) -> Result<File, FileError> {
        self.lock("request.lock")
    }

    pub(crate) fn told(&self) -> Option<Told> {
        read(&self.open("status.json")).ok().flatten()
    }

    /// Not waited for until the disk has it: it is about a server that runs.
    pub(crate) fn tell(&self, told: Option<&Told>) -> Result<(), FileError> {
        let path = self.open("status.json");
        let Some(told) = told else {
            return forget(&path);
        };
        write(&path, text_of(&path, told)?.as_bytes(), false)
    }

    /// Does `work` off the async threads: what is written is waited for until the
    /// disk has it.
    pub(crate) async fn aside<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> Result<T, FileError> + Send + 'static,
    ) -> Result<T, FileError> {
        let files = self.clone();
        let done = tokio::task::spawn_blocking(move || work(&files)).await;
        done.unwrap_or_else(|error| {
            Err(FileError {
                path: self.state_dir.clone(),
                why: error.to_string(),
                damaged: false,
            })
        })
    }

    /// While it is kept, neither the server nor a command changes the wish or
    /// what goes with it. Waits for one that does.
    pub(crate) fn lock_wish(&self) -> Result<File, FileError> {
        self.lock(ENDS)
    }

    /// As [`Self::lock_wish`], but one that hangs with it does not keep a person
    /// from ending the link: after some seconds that goes on without.
    pub(crate) async fn lock_to_end(&self, clock: &dyn Clock) -> Option<File> {
        let until = clock.monotonic() + LOCKED;
        loop {
            let file = lock_file(&self.open(ENDS)).ok()?;
            if file.try_lock().is_ok() {
                return Some(file);
            }
            if clock.monotonic() >= until {
                return None;
            }
            clock.sleep(LOCK_LOOK).await;
        }
    }

    /// How often a link was ended. Only that it changed says something.
    pub(crate) fn ends(&self) -> Result<u64, FileError> {
        let path = self.open(ENDS);
        match std::fs::read_to_string(&path) {
            Ok(text) => Ok(text.trim().parse().unwrap_or_default()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(0),
            Err(error) => Err(failed(&path)(error)),
        }
    }

    /// Whoever ends a link says so here, also when there is none: one that an app
    /// brought may be waiting. In place and always as long, so that it works on
    /// a full disk.
    pub(crate) fn count_end(&self) -> Result<u64, FileError> {
        let ends = self.ends()?.wrapping_add(1);
        let path = self.open(ENDS);
        let written = lock_file(&path).and_then(|file| {
            file.write_all_at(format!("{ends:020}\n").as_bytes(), 0)?;
            file.sync_all()
        });
        written.map(|()| ends).map_err(failed(&path))
    }

    pub(crate) fn sign_in(&self) -> Result<Option<SignedIn>, FileError> {
        read(&self.secret(SIGN_IN))
    }

    /// Under [`Self::lock_sign_in`].
    pub(crate) fn set_sign_in(&self, signed_in: &SignedIn) -> Result<(), FileError> {
        write_json(&self.secret(SIGN_IN), signed_in)
    }

    pub(crate) fn forget_sign_in(&self) -> Result<(), FileError> {
        let _one = self.lock_sign_in()?;
        forget(&self.secret(SIGN_IN))
    }

    /// For as long as it is kept, no other process changes the sign-in. Waits
    /// for one that does.
    pub(crate) fn lock_sign_in(&self) -> Result<File, FileError> {
        self.lock("sign-in.lock")
    }

    fn lock(&self, name: &str) -> Result<File, FileError> {
        let path = self.open(name);
        let locked = lock_file(&path).and_then(|file| {
            file.lock()?;
            Ok(file)
        });
        locked.map_err(failed(&path))
    }

    /// The key this server signs with, made when it is first asked for.
    pub(crate) fn key(&self, random: &dyn Random) -> Result<SigningKey, FileError> {
        let path = self.secret(KEY);
        let mut seed = [0; 32];
        random.fill(&mut seed);
        write_once(&path, &seed).map_err(failed(&path))?;
        // Also when it was there already, or somebody else was quicker.
        let seed = std::fs::read(&path).map_err(failed(&path))?;
        SigningKey::from_seed(&seed).ok_or_else(|| FileError {
            path,
            why: "not a key: it should have 32 bytes".to_owned(),
            damaged: true,
        })
    }

    /// Writes down that a note was used; false if it was already. Both of its
    /// names count, so a note with one of them in another is refused too.
    pub(crate) fn use_up(
        &self,
        note: Note,
        names: [&str; 2],
        now: DateTimeUtc,
    ) -> Result<bool, FileError> {
        let mut fresh = true;
        for (prefix, name) in note.prefixes().into_iter().zip(names) {
            // The hash: what the service signed must not name a file.
            let hash = Sha256::digest(name);
            let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
            let path = self.secret(&format!("{prefix}{hash}.bin"));
            fresh &= mark(&path, now.format_iso().as_bytes()).map_err(failed(&path))?;
        }
        Ok(fresh)
    }

    /// One that makes no sense counts as none.
    pub(crate) fn uptime(&self) -> Result<Option<History>, FileError> {
        match read(&self.open(UPTIME)) {
            Err(FileError { damaged: true, .. }) => Ok(None),
            read => read,
        }
    }

    pub(crate) fn set_uptime(&self, history: &History) -> Result<(), FileError> {
        write_json(&self.open(UPTIME), history)
    }

    /// Removes the markers whose notes the time check refuses by itself.
    pub(crate) fn prune(&self, now: DateTimeUtc) -> io::Result<()> {
        let now = Duration::from_millis(now.millis().try_into().unwrap_or_default());
        let Some(oldest) = now.checked_sub(MARKER_AGE) else {
            return Ok(());
        };
        let oldest = SystemTime::UNIX_EPOCH + oldest;
        let entries = match std::fs::read_dir(self.state_dir.join(SECRETS)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let is_marker = name.to_str().is_some_and(|name| {
                let notes = [Note::Mint, Note::Health];
                let mut prefixes = notes.into_iter().flat_map(Note::prefixes);
                name.ends_with(".bin") && prefixes.any(|prefix| name.starts_with(prefix))
            });
            if !is_marker {
                continue;
            }
            // One that is gone meanwhile is what was wanted.
            let old = entry
                .metadata()
                .and_then(|found| found.modified())
                .is_ok_and(|written| written < oldest);
            if old {
                gone(&entry.path())?;
            }
        }
        Ok(())
    }
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, FileError> {
    match std::fs::read(path) {
        // Without the words of the error: they can quote the file.
        Ok(text) => serde_json::from_slice(&text)
            .map(Some)
            .map_err(|error| FileError {
                path: path.to_owned(),
                why: format!("not what talia wrote (line {})", error.line()),
                damaged: true,
            }),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(failed(path)(error)),
    }
}

fn folder_of(path: &Path) -> io::Result<&Path> {
    let folder = path.parent().unwrap_or(Path::new("."));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    Ok(folder)
}

/// A file with `bytes` that has no name of its own yet and is for the owner
/// only from the first byte on.
fn unnamed(path: &Path, bytes: &[u8], lasting: bool) -> io::Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(folder_of(path)?)?;
    file.write_all(bytes)?;
    if lasting {
        file.as_file().sync_all()?;
    }
    Ok(file)
}

/// Whole or not at all. `lasting`: also when the machine loses its power.
fn write(path: &Path, bytes: &[u8], lasting: bool) -> Result<(), FileError> {
    let written = unnamed(path, bytes, lasting).and_then(|file| Ok(file.persist(path)?));
    written.map(drop).map_err(failed(path))
}

fn text_of(path: &Path, value: &impl Serialize) -> Result<String, FileError> {
    talia_json::to_string(value).map_err(|error| FileError {
        path: path.to_owned(),
        why: error.to_string(),
        damaged: false,
    })
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), FileError> {
    write(path, text_of(path, value)?.as_bytes(), true)
}

fn lock_file(path: &Path) -> io::Result<File> {
    folder_of(path)?;
    std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
}

fn forget(path: &Path) -> Result<(), FileError> {
    gone(path).map_err(failed(path))
}

/// As [`forget`], and it does not come back when the machine loses its power,
/// as far as the file system can promise that. It is gone by then, so a folder
/// that cannot be synced, as on some network drives, is no reason to stop.
fn forget_for_good(path: &Path) -> Result<(), FileError> {
    forget(path)?;
    let folder = path.parent().unwrap_or(Path::new("."));
    if let Err(error) = File::open(folder).and_then(|folder| folder.sync_all())
        && error.kind() != ErrorKind::NotFound
    {
        tracing::debug!(%error, folder = %folder.display(), "could not sync a folder");
    }
    Ok(())
}

/// As [`write`], but a file that is there stays as it is.
fn write_once(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.try_exists()? {
        return Ok(());
    }
    match unnamed(path, bytes, true)?.persist_noclobber(path) {
        Err(error) if error.error.kind() != ErrorKind::AlreadyExists => Err(error.error),
        _ => Ok(()),
    }
}

/// False if the marker is there already. One that a stop left empty counts.
fn mark(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    folder_of(path)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path);
    match file {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        file => {
            let mut file = file?;
            file.write_all(bytes)?;
            // A note must stay used also when the machine loses its power.
            file.sync_all()?;
            Ok(true)
        }
    }
}

fn gone(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
