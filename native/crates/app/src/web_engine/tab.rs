//! A browser's tab in the web engine: what it is told and what it says. Its cookies and storage
//! belong to a profile and stay on this computer.
//!
//! A page may do anything: what comes from it is only words here. It goes to web addresses alone, is
//! given neither camera, microphone nor place, opens another tab only after a press, and what it
//! downloads lies under a name of ours until the person saves it. The engines hold it to that and
//! say no more than a screen can use, however much a page does.

use std::fmt;
use std::path::PathBuf;
use std::rc::Rc;

use rune::Waker;
use talia_native_client::browser_extras::Scheme;

use super::Web;

/// So many downloads lie here until the person saves or dismisses them; no more are begun.
#[cfg(any(target_os = "macos", test))]
pub(crate) const MOST_DOWNLOADS: usize = 20;
/// No download is larger.
#[cfg(any(target_os = "macos", test))]
pub(crate) const LARGEST_DOWNLOAD: u64 = 1 << 30;
/// Tabs that pages opened and the app has not taken yet.
#[cfg(any(target_os = "macos", test))]
pub(crate) const MOST_NEW: usize = 8;
/// The longest title and address that are passed on, in signs.
#[cfg(any(target_os = "macos", test))]
pub(crate) const LONGEST: (usize, usize) = (512, 16_384);

/// Whose cookies a tab has.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Profile {
    /// Kept in this folder, whose name is this number.
    Kept(PathBuf, u128),
    /// Kept nowhere: gone with the last tab of this number.
    Incognito(u128),
}

impl Profile {
    /// The profile `id` of the browser of the server `environment`: two servers have two
    /// `localhost`, and what one's page keeps there is not for the other's.
    #[must_use]
    pub fn new(folder: &std::path::Path, environment: &str, id: &str) -> Self {
        // Not a secret, only a short name that is a file's and an identifier of the system's.
        let mut number = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
        for byte in environment.bytes().chain([0]).chain(id.bytes()) {
            number = (number ^ u128::from(byte)).wrapping_mul(0x0100_0000_0000_0000_0000_013b);
        }
        if id == talia_native_client::browser_settings::profiles::INCOGNITO_ID {
            return Self::Incognito(number);
        }
        Self::Kept(folder.join(format!("{number:032x}")), number)
    }
}

/// What a new tab is.
pub struct Opened {
    pub address: String,
    pub profile: Profile,
    /// The folder that downloads come into. It is the engine's.
    pub downloads: PathBuf,
    pub waker: Option<Waker>,
}

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Opened")
            .field("address", &self.address)
            .field("profile", &self.profile)
            .finish_non_exhaustive()
    }
}

/// What of a profile is thrown away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    /// Everything a site knows the person by.
    Cookies,
    Cache,
    All,
}

/// What a tab does.
#[derive(Clone, Debug, PartialEq)]
pub enum Does {
    Go(String),
    Back,
    Forward,
    Stop,
    Reload,
    /// Without what the cache has.
    HardReload,
    Zoom(f64),
    /// The colours pages are asked to use, and whether the system's are dark now.
    Scheme(Scheme, bool),
    /// Whether anybody sees it: a hidden page draws nothing.
    Seen(bool),
    /// The answer to a [`Question`].
    Answer(bool, String),
    /// A name and a password, or none.
    SignIn(Option<(String, String)>),
    /// The files for the page's picker; none cancels it.
    Give(Vec<PathBuf>),
    /// Looks for the words and marks them, from the top on; no words end it.
    Find(String),
    /// The next place of the words, or the one before.
    FindOn(bool),
    /// The download of this number is saved or not wanted: its file goes.
    Drop(u32),
}

/// Where a tab is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// How many loads were begun until now.
    pub begun: u32,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
}

/// A page that did not load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failed {
    /// Which load it was.
    pub begun: u32,
    pub url: String,
    pub code: i64,
    /// Chromium's name for it where there is one, as the other tabs have it, else the engine's words.
    pub description: String,
}

/// `alert`, `confirm`, `prompt` or `beforeunload`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub kind: &'static str,
    pub message: String,
    pub default: String,
}

/// What a tab says.
#[derive(Clone, Debug)]
pub enum News {
    At(Place),
    Failed(Failed),
    /// What ran the page ended. The tab is still there and may load again.
    Crashed,
    /// The page opened another tab, which runs already.
    Popup(Rc<dyn Tab>),
    /// The person wants this address in a tab of its own.
    Opens(String),
    /// The page closed itself.
    Closed,
    Asks(Question),
    Asked,
    /// A server wants a name and a password: its host and port, what it says it is, and whether the
    /// last ones were wrong.
    SignIn {
        host: String,
        realm: String,
        again: bool,
    },
    SignedIn,
    /// The page wants files: whether several, and which kinds.
    Files(bool, String),
    Filed,
    Downloaded {
        number: u32,
        /// As the page or its server calls it.
        name: String,
        size: u64,
        file: PathBuf,
    },
    /// A download of this name did not end.
    Broken(String),
    /// In how many places the words were found.
    Found(u32),
}

/// A tab that runs. Dropping it closes it.
pub trait Tab: Web {
    fn does(&self, does: Does);
    /// What it said since, in its order.
    fn news(&self) -> Vec<News>;
}

/// What a failure of the engine is in Chromium's words, with Chromium's number: by its kind, its
/// number and its words.
#[must_use]
pub(crate) fn failure(kind: &str, code: i64, words: &str) -> (i64, String) {
    let (code, name) = match (kind, code) {
        // GIO's, as WebKitGTK passes them on.
        ("g-resolver-error-quark", _) | ("NSURLErrorDomain", -1003 | -1006) => {
            (-105, "ERR_NAME_NOT_RESOLVED")
        }
        ("g-io-error-quark", 39) | ("NSURLErrorDomain", -1004) => (-102, "ERR_CONNECTION_REFUSED"),
        ("g-io-error-quark", 24) | ("NSURLErrorDomain", -1001) => {
            (-118, "ERR_CONNECTION_TIMED_OUT")
        }
        ("g-io-error-quark", 44) | ("NSURLErrorDomain", -1005) => (-101, "ERR_CONNECTION_RESET"),
        ("g-io-error-quark", 37..=38) | ("NSURLErrorDomain", -1009) => {
            (-106, "ERR_INTERNET_DISCONNECTED")
        }
        ("NSURLErrorDomain", -1007) => (-310, "ERR_TOO_MANY_REDIRECTS"),
        // GTlsCertificateFlags: unknown authority 1, bad identity 2, not yet 4, expired 8.
        ("certificate", flags) if flags & 1 != 0 => (-202, "ERR_CERT_AUTHORITY_INVALID"),
        ("certificate", flags) if flags & 2 != 0 => (-200, "ERR_CERT_COMMON_NAME_INVALID"),
        ("certificate", flags) if flags & 12 != 0 => (-201, "ERR_CERT_DATE_INVALID"),
        ("certificate", _) => (-207, "ERR_CERT_INVALID"),
        ("NSURLErrorDomain", -1202 | -1203) => (-202, "ERR_CERT_AUTHORITY_INVALID"),
        ("NSURLErrorDomain", -1201 | -1204) => (-201, "ERR_CERT_DATE_INVALID"),
        ("NSURLErrorDomain", -1200) => (-107, "ERR_SSL_PROTOCOL_ERROR"),
        (_, code) => return (if code == 0 { -2 } else { code }, words.to_owned()),
    };
    (code, name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_servers_and_two_profiles_share_nothing() {
        let folder = std::path::Path::new("/kept");
        let one = Profile::new(folder, "server-1", "default");
        assert_eq!(one, Profile::new(folder, "server-1", "default"));
        let others = [
            Profile::new(folder, "server-2", "default"),
            Profile::new(folder, "server-1", "default2"),
            Profile::new(folder, "server-1default", ""),
            Profile::new(folder, "server-1", "incognito"),
        ];
        assert!(others.iter().all(|other| *other != one));
        let Profile::Kept(path, number) = one else {
            panic!("kept")
        };
        assert_eq!(path, folder.join(format!("{number:032x}")));
        assert!(matches!(others[3], Profile::Incognito(_)));
    }

    #[test]
    fn a_failure_is_named_as_the_other_tabs_name_it() {
        let named = |kind, code| failure(kind, code, "words").1;
        assert_eq!(named("g-io-error-quark", 39), "ERR_CONNECTION_REFUSED");
        assert_eq!(named("g-resolver-error-quark", 0), "ERR_NAME_NOT_RESOLVED");
        assert_eq!(named("certificate", 9), "ERR_CERT_AUTHORITY_INVALID");
        assert_eq!(named("NSURLErrorDomain", -1003), "ERR_NAME_NOT_RESOLVED");
        assert_eq!(failure("other", 7, "words"), (7, "words".to_owned()));
    }
}
