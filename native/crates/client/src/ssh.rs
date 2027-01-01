//! A machine reached over SSH, as the web app's desktop reaches one (`packages/ssh`,
//! `ssh/DesktopSshEnvironment.ts`): the system's own `ssh`, one connection that the person signs
//! in to once, talia's server started there, and a door on this computer that leads to it.
//!
//! **What gives access**: [`link`] signs in, starts a program on the other machine, takes a
//! pairing code from it and opens a port on `127.0.0.1` that leads there. An answer to a question
//! goes to `ssh` and nowhere else: it is not kept, not written to a file and not logged. An
//! unknown host key is always asked about, whatever the person's `ssh` settings say.

mod hosts;
mod link;
mod log;
mod many;
mod why;

use std::io::{self, Write as _};

use serde::{Deserialize, Serialize};

pub use hosts::{Found, From, discover, parse_known_hosts};
pub use link::{Door, Kind, Link, Opening, Options, Question, Revived, Step, Updating, is_silent};
pub use log::note;
pub use many::{Host, hosts};
pub use why::{Again, known_reason};

use crate::store::Store;

/// What to connect to: a name of the person's `ssh` settings or a host, and what was typed
/// beside it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub alias: String,
    pub hostname: String,
    pub username: Option<String>,
    pub port: Option<u16>,
}

/// Why it did not work. The words are shown to the person.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SshError {
    #[error("SSH host or alias is required.")]
    NoHost,
    #[error("SSH port must be between 1 and 65535.")]
    Port,
    /// It would be read as an option of `ssh`, or is no name at all.
    #[error("\"{0}\" is not a name SSH can connect to.")]
    Name(String),
    #[error("The sign-in was cancelled.")]
    Cancelled,
    /// Nobody knows whether it passes.
    #[error("{0}")]
    Failed(String),
    /// The network, or the other machine, or its server: another try may do.
    #[error("{0}")]
    Away(String),
    /// A question stood until its time was over.
    #[error("{0}")]
    Unanswered(String),
    /// The other machine takes no sign-in that `ssh` has for it.
    #[error("{0}")]
    SignIn(String),
    /// The key of the other machine is not known, or another one than before.
    #[error("{0}")]
    HostKey(String),
    /// The machine is reached, and its server is not the one that is saved.
    #[error("{0}")]
    OtherServer(String),
    /// Another version is being put in the server's place, which starts it itself.
    #[error("talia on {0} is being updated. Try connecting again in a moment.")]
    Updating(String),
    /// The other machine was asked and says why it does not do it.
    #[error("{0}")]
    Refused(String),
    #[error(
        "talia is not installed on {0}. Install it there first: this app cannot download it, as \
         talia has no published release yet."
    )]
    NoProgram(String),
}

/// A name that goes into a command of `ssh`: never one that reads as an option.
fn named(name: &str) -> Result<(), SshError> {
    let odd = |c: char| c.is_whitespace() || c.is_control();
    if name.starts_with('-') || name.chars().any(odd) {
        return Err(SshError::Name(name.chars().take(80).collect()));
    }
    Ok(())
}

impl Target {
    /// What was typed (the web app's `parseManualDesktopSshTarget`): `host`, `user@host`,
    /// `host:port`, `[v6]:port` or `ssh://user@host:port`.
    ///
    /// # Errors
    /// When there is no host, the port is none, or a name is one `ssh` cannot take.
    pub fn typed(host: &str, username: &str, port: &str) -> Result<Self, SshError> {
        let raw = host.trim();
        if raw.is_empty() {
            return Err(SshError::NoHost);
        }
        let uri = raw
            .get(..6)
            .filter(|start| start.eq_ignore_ascii_case("ssh://"))
            .map(|_| raw[6..].strip_suffix('/').unwrap_or(&raw[6..]));
        let mut hostname = uri.unwrap_or(raw);
        let mut user = Some(username.trim().to_owned()).filter(|user| !user.is_empty());
        let mut number: Option<u64> = None;
        if let Some(at) = hostname.rfind('@').filter(|at| *at > 0) {
            let inline = hostname[..at].trim();
            hostname = hostname[at + 1..].trim();
            if user.is_none() && !inline.is_empty() {
                user = Some(match uri {
                    Some(_) => decoded(inline),
                    None => inline.to_owned(),
                });
            }
        }
        if let Some((inside, after)) = bracketed(hostname) {
            hostname = inside.trim();
            number = after.map(digits);
        } else if let Some((before, after)) = hostname.split_once(':')
            && !after.is_empty()
            && after.bytes().all(|byte| byte.is_ascii_digit())
        {
            hostname = before.trim();
            number = Some(digits(after));
        }
        let port = port.trim();
        if !port.is_empty() {
            number = Some(if port.bytes().all(|byte| byte.is_ascii_digit()) {
                digits(port)
            } else {
                0
            });
        }
        if hostname.is_empty() {
            return Err(SshError::NoHost);
        }
        let port = match number {
            None => None,
            Some(number) => Some(
                u16::try_from(number)
                    .ok()
                    .filter(|port| *port > 0)
                    .ok_or(SshError::Port)?,
            ),
        };
        named(hostname)?;
        if let Some(user) = &user {
            named(user)?;
        }
        Ok(Self {
            alias: hostname.to_owned(),
            hostname: hostname.to_owned(),
            username: user,
            port,
        })
    }

    /// What `ssh` is told to connect to.
    #[must_use]
    pub fn destination(&self) -> String {
        let name = match self.alias.trim() {
            "" => self.hostname.trim(),
            alias => alias,
        };
        match &self.username {
            Some(user) => format!("{user}@{name}"),
            None => name.to_owned(),
        }
    }

    /// What to type on this computer to have `command` run on the machine, in a terminal of its own.
    /// It has the name, the user and the port that the person gave, and nothing that `ssh` looked up.
    #[must_use]
    pub fn runs(&self, command: &str) -> String {
        let port = self.port.map(|port| format!("-p {port} "));
        let to = self.destination();
        let is_plain = |c: char| c.is_ascii_alphanumeric() || "@.:_-".contains(c);
        let to = if to.chars().all(is_plain) {
            to
        } else {
            quoted(&to)
        };
        // The shell there reads the command, and not the one here.
        let port = port.unwrap_or_default();
        format!("ssh -t {port}{to} {}", quoted(command))
    }

    /// How a person is told of it: with its port, where that is not the usual one.
    #[must_use]
    pub fn name(&self) -> String {
        match self.port {
            None | Some(22) => self.destination(),
            Some(port) => format!("{}:{port}", self.destination()),
        }
    }

    /// The same for the same machine and sign-in: upstream's `remoteStateKey`.
    #[must_use]
    pub fn key(&self) -> String {
        use std::fmt::Write as _;

        let text = format!(
            "{}\0{}\0{}\0{}",
            self.alias,
            self.hostname,
            self.username.as_deref().unwrap_or(""),
            self.port.map(|port| port.to_string()).unwrap_or_default(),
        );
        let hash = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
        let mut key = String::with_capacity(16);
        for byte in &hash.as_ref()[..8] {
            let _ = write!(key, "{byte:02x}");
        }
        key
    }

    /// The address a machine reached this way is saved under. It is no address: `.invalid` is
    /// never resolved, so its sign-in can go nowhere unless the door to the machine is open.
    #[must_use]
    pub fn saved_origin(&self) -> String {
        format!("http://{}.ssh.invalid", self.key())
    }
}

/// Whether a saved address is one of [`Target::saved_origin`].
#[must_use]
pub fn over_ssh(origin: &str) -> bool {
    origin.starts_with("http://") && origin.ends_with(".ssh.invalid")
}

/// A word of a shell, whatever is in it.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// `[host]` or `[host]:port`.
fn bracketed(text: &str) -> Option<(&str, Option<&str>)> {
    let (inside, after) = text.strip_prefix('[')?.split_once(']')?;
    if inside.is_empty() {
        return None;
    }
    if after.is_empty() {
        return Some((inside, None));
    }
    let port = after.strip_prefix(':')?;
    let number = !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
    number.then_some((inside, Some(port)))
}

/// A number of digits; one too large for any port stays too large.
fn digits(text: &str) -> u64 {
    text.parse().unwrap_or(u64::MAX)
}

/// The percent-encoded user of an `ssh://` address. One that is badly encoded stays as typed.
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let pair = text.get(at + 1..at + 3);
            let pair = pair.filter(|pair| pair.bytes().all(|byte| byte.is_ascii_hexdigit()));
            let Some(byte) = pair.and_then(|pair| u8::from_str_radix(pair, 16).ok()) else {
                return text.to_owned();
            };
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// The machines reached over SSH, each under its server's id, and the name this app goes by on
/// them: `ssh.json` beside the saved sign-ins. Nothing in it is a secret.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Saved {
    /// Which app started a server there, so that it stops no other's.
    pub launcher: String,
    pub machines: std::collections::BTreeMap<String, Target>,
}

impl Saved {
    /// Empty when there is none or it cannot be read.
    #[must_use]
    pub fn read(store: &Store) -> Self {
        let text = std::fs::read(store.folder().join("ssh.json")).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    /// This app's name on other machines, made on first use.
    ///
    /// # Errors
    /// When there are no random numbers or the file cannot be written.
    pub fn launcher(store: &Store) -> io::Result<String> {
        let saved = Self::read(store);
        if !saved.launcher.is_empty() {
            return Ok(saved.launcher);
        }
        let name = random()?;
        Self::change(store, |saved| {
            if saved.launcher.is_empty() {
                saved.launcher.clone_from(&name);
            }
        })?;
        Ok(Self::read(store).launcher)
    }

    /// Reads, changes and writes it.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn change(store: &Store, with: impl FnOnce(&mut Self)) -> io::Result<()> {
        // The app changes it on more than one thread, and each writes what it read.
        static CHANGES: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = { CHANGES.lock() }.unwrap_or_else(std::sync::PoisonError::into_inner);
        store.make_folder()?;
        let mut saved = Self::read(store);
        with(&mut saved);
        let file = store.folder().join("ssh.json");
        crate::device::before_replacing(&file)?;
        let beside = file.with_extension(format!("json.new-{}", std::process::id()));
        let _ = std::fs::remove_file(&beside);
        let mut options = std::fs::File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options.open(&beside).and_then(|mut open| {
            open.write_all(&serde_json::to_vec(&saved)?)?;
            open.sync_all()?;
            std::fs::rename(&beside, &file)
        });
        if written.is_err() {
            let _ = std::fs::remove_file(&beside);
        }
        written
    }
}

/// 32 random hexadecimal digits.
fn random() -> io::Result<String> {
    use std::fmt::Write as _;

    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    let mut text = String::with_capacity(32);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    Ok(text)
}
