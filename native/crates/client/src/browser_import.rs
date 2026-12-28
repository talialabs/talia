//! Cookies of another browser on this computer, read once for a profile of talia's own browser:
//! upstream's `apps/desktop/src/preview/BrowserImport`, without its parts for Windows.
//!
//! These are sign-ins, so:
//! - [`list_now`] and [`read_now`] ask the administrator's policy first, and one that cannot be used forbids.
//! - Only a profile that a listing made at that moment has is read, never a path that was handed in.
//! - The source is opened to be read and nothing is written: upstream reads from a copy in a
//!   temporary folder, here it is one read transaction, so that nothing has to be deleted.
//! - The key of a Chromium comes from the Keychain or the keyring, which ask the person themselves.
//! - What failed is one of a few words ([`Reason`]). No error of a library goes on, since those name
//!   files, and [`Cookie`] and the keys do not show what they hold.
//!
//! Everything here blocks, on the disk and for as long as the person needs for the system's question,
//! so it is for a thread of its own.

use std::net::IpAddr;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use talia_managed_policy::Places;
use talia_prims::Clock;

mod chromium;
mod database;
mod firefox;
#[cfg(not(target_os = "macos"))]
mod keyring;
mod keys;
mod running;
mod safari;
mod sources;
pub mod wizard;
mod writable;

pub use keys::{Secret, Secrets};
pub use sources::SourceId;
pub use writable::{Count, Imported, Writable};

/// The two systems the app is for. Both are compiled everywhere, so that both are tested everywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Linux,
}

/// What of this computer is looked at. A test makes its own, with a home of its own.
#[derive(Clone)]
pub struct Computer {
    pub platform: Platform,
    pub home: PathBuf,
    /// `XDG_CONFIG_HOME` or `~/.config`.
    pub config_home: PathBuf,
    /// `CHROME_CONFIG_HOME`, which Chrome and Chromium alone follow, or the same.
    pub chrome_config_home: PathBuf,
    /// The name that a Chromium writes into its lock.
    pub host_name: String,
    /// The numbers this computer has. Asked only for a Firefox that has a lock.
    pub addresses: Arc<dyn Fn() -> Vec<IpAddr> + Send + Sync>,
    pub secrets: Arc<dyn Secrets>,
    /// Opens the page of System Settings where a Mac's person switches on Full Disk Access.
    pub asks_access: Arc<dyn Fn() -> bool + Send + Sync>,
    pub policy: Places,
    pub clock: Arc<dyn Clock>,
}

impl Computer {
    /// This one, as its environment says.
    #[must_use]
    pub fn this() -> Self {
        let path = |name: &str| {
            let path = std::env::var_os(name).map(PathBuf::from);
            path.filter(|path| path.is_absolute())
        };
        let home = path("HOME").unwrap_or_default();
        let config_home = path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        Self {
            platform: if cfg!(target_os = "macos") {
                Platform::Mac
            } else {
                Platform::Linux
            },
            chrome_config_home: path("CHROME_CONFIG_HOME").unwrap_or_else(|| config_home.clone()),
            home,
            config_home,
            host_name: running::host_name(),
            addresses: Arc::new(running::addresses),
            secrets: Arc::new(keys::OfTheSystem),
            asks_access: Arc::new(open_full_disk_access),
            policy: Places::default(),
            clock: Arc::new(talia_prims::SystemClock::new()),
        }
    }
}

/// `MacPermission.ts`. False when it did not open.
fn open_full_disk_access() -> bool {
    let mut open = Command::new("/usr/bin/open");
    open.arg(
        "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
    );
    open.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cfg!(target_os = "macos") && open.status().is_ok_and(|status| status.success())
}

/// Why nothing can be imported from a browser, or was not (`BrowserImportFailureReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    NotInstalled,
    NeedsKeychainApproval,
    KeychainItemMissing,
    NeedsFullDiskAccess,
    BrowserRunning,
    UnsupportedPlatform,
    KeychainUnavailable,
    UnknownSourceProfile,
    SessionUnavailable,
    ProfileNotSaved,
    ProfileLimitReached,
    ReadFailed,
}

impl Reason {
    /// Upstream's words for a person (`BROWSER_IMPORT_FAILURE_COPY`).
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::NotInstalled => "Not installed on this machine.",
            Self::NeedsKeychainApproval => "Needs Keychain access to read its cookies.",
            Self::KeychainItemMissing => {
                "No encryption key in your Keychain. Sign in to that browser once, then retry."
            }
            Self::NeedsFullDiskAccess => {
                "Give talia Full Disk Access in System Settings → Privacy & Security, then retry."
            }
            Self::BrowserRunning => "Quit the browser first so its cookie database can be read.",
            Self::UnsupportedPlatform => {
                "Importing from this browser isn't possible on this platform."
            }
            Self::KeychainUnavailable => {
                "The system keyring could not be accessed. Make sure your desktop keyring is \
                 running and unlocked, then retry."
            }
            Self::UnknownSourceProfile => "That browser profile no longer exists.",
            Self::SessionUnavailable => "The target profile could not be opened.",
            Self::ProfileNotSaved => {
                "The cookies were imported, but the new profile couldn't be saved. Try again."
            }
            Self::ProfileLimitReached => {
                "You've reached the profile limit. Delete a profile or import into an existing one."
            }
            Self::ReadFailed => "The browser's cookie database could not be read.",
        }
    }
}

/// Why an import did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The administrator's policy, in words for the person.
    Policy(String),
    Because(Reason),
}

impl From<Reason> for Refused {
    fn from(reason: Reason) -> Self {
        Self::Because(reason)
    }
}

impl Refused {
    #[must_use]
    pub fn words(&self) -> &str {
        match self {
            Self::Policy(words) => words,
            Self::Because(reason) => reason.words(),
        }
    }
}

/// A profile of another browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceProfile {
    /// Its folder, in that of the browser or with its whole path. What [`read_now`] is told.
    pub directory: String,
    pub name: String,
    /// None where they cannot be counted, as in Safari.
    pub cookies: Option<i64>,
}

/// A browser, with its profiles or with why nothing can be imported from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: SourceId,
    pub profiles: Result<Vec<SourceProfile>, Reason>,
}

/// To which requests from other sites a cookie is sent, as the browser has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    /// The site did not say.
    Unspecified,
    None,
    Lax,
    Strict,
}

/// One cookie of another browser.
#[derive(Clone, PartialEq)]
pub struct Cookie {
    /// Without the dot in front.
    pub host: String,
    /// There was a dot in front: it is for the sub-domains too.
    pub is_for_domain: bool,
    pub name: String,
    pub value: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Seconds since 1970; none for one that ends with the browser.
    pub expires: Option<f64>,
    pub same_site: SameSite,
}

impl std::fmt::Debug for Cookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cookie(..)")
    }
}

impl Cookie {
    fn at(host: &str) -> (String, bool) {
        (bare(host).to_owned(), host.starts_with('.'))
    }
}

/// `bareHost`.
fn bare(host: &str) -> &str {
    host.strip_prefix('.').unwrap_or(host)
}

/// The cookies of one profile.
#[derive(Clone, Default, PartialEq)]
pub struct Jar {
    pub cookies: Vec<Cookie>,
    /// How many could not be taken: not deciphered, or for one site inside of another alone.
    pub unreadable: usize,
    /// Of which sites those are, each once.
    pub unreadable_hosts: Vec<String>,
}

impl std::fmt::Debug for Jar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Jar({}, {})", self.cookies.len(), self.unreadable)
    }
}

/// Every browser that upstream knows, in its order (`listSources`), or `only` one of them.
async fn list(computer: Computer, only: Option<SourceId>) -> Vec<Source> {
    let listed = tokio::task::spawn_blocking(move || match only {
        Some(id) => vec![sources::one(&computer, id)],
        None => sources::list(&computer),
    });
    listed.await.unwrap_or_default()
}

/// Why the administrator's policy forbids to import (`checkBrowserImportPolicy`), in words for the
/// person; None where it does not.
async fn forbidden(computer: &Computer) -> Option<String> {
    match talia_managed_policy::read(&computer.policy, &*computer.clock).await {
        Ok(policy) => { policy.filter(|policy| !policy.browser_cookie_import) }.map(|policy| {
            format!(
                "{}'s policy does not allow importing browser cookies.",
                policy.organization
            )
        }),
        Err(unusable) => Some(format!(
            "The managed policy at {} could not be read, so importing browser cookies is not allowed.",
            unusable.path.display()
        )),
    }
}

/// The cookies of a profile that [`list`] gave (the first half of `importCookies`). On a Mac and with
/// a keyring the system may ask the person, which has no time limit.
async fn read(computer: Computer, source: SourceId, directory: String) -> Result<Jar, Refused> {
    if let Some(words) = forbidden(&computer).await {
        return Err(Refused::Policy(words));
    }
    let read = tokio::task::spawn_blocking(move || sources::read(&computer, source, &directory));
    // It ends in a panic alone, whose own words are not for here.
    Ok(read.await.unwrap_or(Err(Reason::ReadFailed))?)
}

/// Waits for it on this thread, which has no tokio of its own.
fn wait_for<T>(work: impl Future<Output = T>) -> Option<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    runtime.ok().map(|runtime| runtime.block_on(work))
}

/// The browsers, or `only` one of them, for a thread of the app's; or why the administrator's policy
/// forbids it. Then nothing is looked at.
pub fn list_now(computer: Computer, only: Option<SourceId>) -> Result<Vec<Source>, String> {
    let listed = wait_for(async {
        match forbidden(&computer).await {
            Some(words) => Err(words),
            None => Ok(list(computer, only).await),
        }
    });
    listed.unwrap_or_else(|| Ok(Vec::new()))
}

/// The cookies of a profile that [`list_now`] gave, for a thread of the app's.
pub fn read_now(computer: Computer, source: SourceId, directory: String) -> Result<Jar, Refused> {
    wait_for(read(computer, source, directory)).unwrap_or(Err(Reason::ReadFailed.into()))
}

#[cfg(test)]
mod tests;
