//! A browser's tab in the web engine: what it is told and what it says. Its cookies and storage
//! belong to a profile and stay on this computer.
//!
//! A page may do anything: what comes from it is only words here. It goes to web addresses alone, is
//! given neither camera, microphone nor place, opens another tab only after a press, and what it
//! downloads lies under a name of ours until the person saves it. The engines hold it to that and
//! say no more than a screen can use, however much a page does.

use std::any::Any;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use rune::{Color, El, Waker};
use talia_native_client::browser::driver::{self, Order};
use talia_native_client::browser::marks::Script;
use talia_native_client::browser::stand_in::StandIn;
use talia_native_client::browser_extras::Scheme;
use talia_native_client::browser_import::Cookie;

use super::Web;

/// Whose cookies a tab has.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Profile {
    /// Kept in this folder, whose name is this number.
    Kept(PathBuf, u128),
    /// Kept nowhere: gone with the last tab of this number.
    Incognito(u128),
}

/// A number for this name. Not a secret, only short, a file's name and an identifier of the system's.
fn number<'a>(name: impl IntoIterator<Item = &'a str>) -> u128 {
    let mut number = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
    let mut add = |byte: u8| {
        number = (number ^ u128::from(byte)).wrapping_mul(0x0100_0000_0000_0000_0000_013b);
    };
    for (at, part) in name.into_iter().enumerate() {
        if at > 0 {
            add(0);
        }
        part.bytes().for_each(&mut add);
    }
    number
}

impl Profile {
    /// The folder in `folder` with all profiles of the server `environment`.
    #[must_use]
    pub fn folder_of(folder: &Path, environment: &str) -> PathBuf {
        folder.join(format!("{:032x}", number([environment])))
    }

    /// The profile `id` of the browser of the server `environment`: two servers have two
    /// `localhost`, and what one's page keeps there is not for the other's.
    #[must_use]
    pub fn new(folder: &Path, environment: &str, id: &str) -> Self {
        let number = number([environment, id]);
        if id == talia_native_client::browser_settings::profiles::INCOGNITO_ID {
            return Self::Incognito(number);
        }
        let server = Self::folder_of(folder, environment);
        Self::Kept(server.join(format!("{number:032x}")), number)
    }

    /// The first version had no folder for each server: what is there from then comes into its place.
    pub(crate) fn bring_over(&self) {
        let Self::Kept(folder, _) = self else {
            return;
        };
        let mut above = folder.ancestors().skip(1);
        if let (Some(server), Some(profiles), Some(name)) =
            (above.next(), above.next(), folder.file_name())
            && !folder.exists()
            && profiles.join(name).is_dir()
            && std::fs::create_dir_all(server).is_ok()
        {
            let _ = std::fs::rename(profiles.join(name), folder);
        }
    }
}

/// In the folder of a profile whose server was removed, until all of it is gone: the engine may have it
/// open still, and the app can end before it lets go.
const GONE: &str = "gone";

/// Marks all profiles in this folder of a server so, and gives their folders. A profile that cannot be
/// marked does not keep the others: the first error comes with them.
pub(crate) fn mark_gone(server: &Path) -> (Vec<PathBuf>, io::Result<()>) {
    let all = match std::fs::read_dir(server) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return (Vec::new(), Ok(())),
        Err(error) => return (Vec::new(), Err(error)),
        Ok(all) => all,
    };
    // The system can lay files of its own beside them.
    let folders = all
        .flatten()
        .filter(|one| one.file_type().is_ok_and(|kind| kind.is_dir()));
    let folders: Vec<_> = folders.map(|one| one.path()).collect();
    let mut marked = Ok(());
    for folder in &folders {
        marked = marked.and(std::fs::write(folder.join(GONE), ""));
    }
    (folders, marked)
}

pub(crate) fn is_gone(profile: &Path) -> bool {
    profile.join(GONE).exists()
}

/// Those that are marked, of all servers.
pub(crate) fn all_gone(profiles: &Path) -> Vec<PathBuf> {
    let inside = |folder: &Path| {
        let there = std::fs::read_dir(folder).into_iter().flatten().flatten();
        there.map(|one| one.path()).collect::<Vec<_>>()
    };
    let servers = inside(profiles);
    let all = servers.iter().flat_map(|server| inside(server));
    all.filter(|profile| is_gone(profile)).collect()
}

/// Takes away the folder of a profile, and its server's with the last one.
pub(crate) fn remove_profile(profile: &Path) -> io::Result<()> {
    remove(profile)?;
    if let Some(server) = profile.parent() {
        // Not while another is in it.
        let _ = std::fs::remove_dir(server);
    }
    Ok(())
}

/// Takes away the folder and all in it, where no program has it open.
pub(crate) fn remove(folder: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Whether websites, files of a project and MCP apps have a sandbox in this computer's web engine, and with that whether
/// tabs run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Tabs {
    /// Nobody has asked for it to be tried yet.
    #[default]
    Untried,
    /// It is being tried.
    Trying,
    Run,
    Not(Unfit),
}

/// Why they cannot, and what the person can do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfit {
    /// It goes on after a sentence about the sandbox where that is what lacks.
    pub why: String,
    /// What to run in a terminal once.
    pub command: Option<String>,
    /// The engine is there, and has no sandbox for a page.
    pub is_boxless: bool,
}

impl Unfit {
    #[must_use]
    pub fn of_websites(&self) -> String {
        let why = &self.why;
        if self.is_boxless {
            format!(
                "Websites run on this computer only inside a sandbox, which keeps them away from \
                 your files. {why}"
            )
        } else {
            why.clone()
        }
    }
}

/// What a new tab is.
pub struct Opened {
    pub address: String,
    pub profile: Profile,
    /// The folder that downloads come into. It is the engine's.
    pub downloads: PathBuf,
    /// The server is on this computer: its `localhost` is this one's. Else such an address is had
    /// from the server's computer, by a door, or not at all ([`News::Local`]).
    pub with_server: bool,
    /// The server, which is on this computer, may have agents work in it ([`Does::Driven`]).
    pub drives: bool,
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

/// Cookies of another browser that go into a profile.
pub struct Import {
    pub profile: Profile,
    pub cookies: Vec<Cookie>,
    /// See [`Opened::downloads`]: the profile's program can be started for this.
    pub downloads: PathBuf,
    pub waker: Option<Waker>,
    /// Is told which of them were not taken, by their place.
    pub done: Sender<Vec<usize>>,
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
    /// See [`Opened::with_server`]. For all tabs of the profile.
    WithServer(bool),
    /// The answer to [`News::Local`], for all tabs of the profile.
    Door(Way),
    /// What is done in the page for an agent, of those orders that no other word here is for.
    Driven(Order),
    /// Whether it draws and takes presses also while nobody sees it, since an agent works in it or it
    /// is recorded.
    Kept(bool),
    /// How large it is for as long as nobody has looked at it.
    Size(u16, u16),
    /// Has it say [`News::Frame`]; with true also when nothing has changed.
    Frame(bool),
    /// Has it say [`News::Shot`].
    Shot,
    /// Runs a script of the app's in the page, which then says [`News::Looked`]. For the page it is no
    /// press of anybody's.
    Look(Script),
}

impl From<Order> for Does {
    fn from(order: Order) -> Self {
        match order {
            Order::Go(address) => Self::Go(address),
            Order::Back => Self::Back,
            Order::Forward => Self::Forward,
            Order::Stop => Self::Stop,
            Order::Reload { is_hard: false } => Self::Reload,
            Order::Reload { is_hard: true } => Self::HardReload,
            Order::Answer(accepts, words) => Self::Answer(accepts, words),
            Order::NoFiles => Self::Give(Vec::new()),
            order => Self::Driven(order),
        }
    }
}

/// The way to `localhost` of the server's computer: the proxy's address, which has the key in it,
/// or none, and then what goes there fails.
#[derive(Clone, PartialEq, Eq)]
pub struct Way {
    /// Which [`News::Local`] it answers.
    pub wish: u64,
    pub proxy: Option<String>,
}

impl fmt::Debug for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Way")
            .field("wish", &self.wish)
            .field("is_open", &self.proxy.is_some())
            .finish()
    }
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

/// A file that a page downloaded. It is there as long as this is, also when its tab is closed.
pub struct Downloaded {
    pub path: PathBuf,
    /// Has the engine throw it away when it goes.
    _held: Box<dyn Any>,
}

impl Downloaded {
    #[must_use]
    pub fn new(path: PathBuf, held: impl Any) -> Rc<Self> {
        let held = Box::new(held);
        Rc::new(Self { path, _held: held })
    }
}

impl fmt::Debug for Downloaded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.path.fmt(f)
    }
}

/// What a page began to download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched {
    /// As the page or its server calls it.
    pub name: String,
    pub url: String,
    /// From its beginning to its end.
    pub took: Duration,
}

/// What a tab says.
#[derive(Clone, Debug)]
pub enum News {
    At(Place),
    Failed(Failed),
    /// What ran the page ended, after so many loads were begun. The tab is still there and may load
    /// again.
    Crashed(u32),
    /// The page opened another tab, which runs already.
    Popup {
        tab: Rc<dyn Tab>,
        /// It asked for a window of its own, as one to sign in is.
        is_window: bool,
        by_agent: bool,
    },
    /// Whoever pressed wants this address in a tab of its own.
    Opens {
        url: String,
        by_agent: bool,
    },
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
        what: Fetched,
        size: u64,
        file: Rc<Downloaded>,
    },
    /// A download did not end.
    Broken(Fetched),
    /// Where the words were found.
    Found(Found),
    /// A tab goes to `localhost` of the server's computer and waits for [`Does::Door`]. A later
    /// wish has a larger number.
    Local {
        wish: u64,
        cannot: Option<Cannot>,
    },
    /// No tab of the profile is there any more, and the door of this wish is not used.
    Free(u64),
    /// What the page shows, or that it shows what it did the last time. Only the page: what the app or
    /// the system draws over it is not in it, nor an agent's pointer.
    Frame(Option<Frame>),
    /// The same with all pixels that it has, or none where it cannot be had.
    Shot(Option<Frame>),
    /// What came of the script of this number.
    Looked(u64, Result<String, String>),
    /// What the person's pointer did on the page, said before the frame that was asked for after it.
    Hand(Hand),
    /// Of a tab that agents work in: what its page's script says, what came of an order, and when a
    /// load begins and its page comes, all in the order in which they were.
    Driven(driver::Heard),
}

/// A picture of what a page shows, for a recording.
#[derive(Clone, PartialEq)]
pub struct Frame {
    pub rgba: Arc<Vec<u8>>,
    pub size: (u32, u32),
    /// How large the page is drawn, in points.
    pub points: (f64, f64),
}

/// What the person's pointer does on a page, in points from the corner of the page as it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hand {
    Move(f64, f64),
    /// The first button went down, and the last one came up.
    Down(f64, f64),
    Up(f64, f64),
    Left,
}

/// What the pointer did since a recording last asked. While nothing is recorded that is no more than
/// the last few things.
#[derive(Debug, Default)]
pub(super) struct Hands {
    did: Vec<Hand>,
    at: Option<(f64, f64)>,
    /// How many buttons are down.
    pub(super) held: u32,
}

const MOST_HANDS: usize = 32;

impl Hands {
    pub(super) fn button(&mut self, is_down: bool) {
        let was = self.held;
        self.held = if is_down {
            was + 1
        } else {
            was.saturating_sub(1)
        };
        if let Some((x, y)) = self.at {
            match (was, self.held) {
                (0, 1) => self.adds(Hand::Down(x, y)),
                (1, 0) => self.adds(Hand::Up(x, y)),
                _ => {}
            }
        }
    }

    pub(super) fn moves(&mut self, x: f64, y: f64) {
        if self.at.replace((x, y)) == Some((x, y)) {
            return;
        }
        if let Some(Hand::Move(..)) = self.did.last() {
            self.did.pop();
        }
        self.adds(Hand::Move(x, y));
    }

    pub(super) fn leaves(&mut self) {
        self.held = 0;
        if self.at.take().is_some() {
            self.adds(Hand::Left);
        }
    }

    fn adds(&mut self, hand: Hand) {
        if self.did.len() >= MOST_HANDS {
            self.did.remove(0);
        }
        self.did.push(hand);
    }

    /// For a recording that begins nothing was done before.
    pub(super) fn takes(&mut self, begins: bool) -> Vec<News> {
        let did = std::mem::take(&mut self.did);
        let did = if begins { Vec::new() } else { did };
        did.into_iter().map(News::Hand).collect()
    }
}

/// More pixels than this are too many to encode as they come. An engine that can make the picture
/// smaller itself does so.
pub const MOST_PIXELS: u32 = 1920 * 1080;

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Frame")
            .field("size", &self.size)
            .field("points", &self.points)
            .finish_non_exhaustive()
    }
}

/// An agent's pointer on a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    /// Where its tip is, in points from the corner of the page as it is drawn.
    pub at: (f64, f64),
    pub opacity: f32,
    /// It presses just now.
    pub presses: bool,
    pub fill: Color,
    pub line: Color,
}

/// Why the engine can take no door.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cannot {
    /// This computer has a proxy of its own, which would be passed by.
    Proxy,
    /// Nothing would keep other sites away from it.
    Guard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Nowhere,
    /// In so many places.
    In(u32),
    /// Not every engine counts.
    Somewhere,
}

/// A tab that runs. Dropping it closes it.
pub trait Tab: Web {
    fn does(&self, does: Does);
    /// What it said since, in its order.
    fn news(&self) -> Vec<News>;
    /// The name by which its engine asks for `localhost` of the server's computer, where that is
    /// another one.
    fn names(&self) -> Option<StandIn> {
        None
    }
    /// The page at this place, below what the app draws over it: that takes all that is pressed there,
    /// and the page none of it.
    fn below(&self, place: El) -> El;
    /// Draws an agent's pointer on the page, or takes it away. False where the app is to draw it: over a
    /// view of the system's, what the app draws would also take the person's presses at that place.
    fn marks(&self, _mark: Option<Mark>) -> bool {
        false
    }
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
        ("g-io-error-quark", 37) => (-109, "ERR_ADDRESS_UNREACHABLE"),
        ("g-io-error-quark", 38) | ("NSURLErrorDomain", -1009) => {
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
    fn of_the_pointer_a_recording_hears_what_it_did_since() {
        let did = |hands: &mut Hands, begins| -> Vec<Hand> {
            let news = hands.takes(begins).into_iter();
            news.filter_map(|one| match one {
                News::Hand(hand) => Some(hand),
                _ => None,
            })
            .collect()
        };
        let mut hands = Hands::default();
        hands.moves(1.0, 1.0);
        assert!(did(&mut hands, true).is_empty(), "that was before");
        hands.moves(2.0, 2.0);
        hands.moves(3.0, 3.0);
        hands.button(true);
        hands.button(true);
        hands.button(false);
        hands.moves(4.0, 4.0);
        hands.button(false);
        hands.leaves();
        hands.leaves();
        assert_eq!(
            did(&mut hands, false),
            [
                Hand::Move(3.0, 3.0),
                Hand::Down(3.0, 3.0),
                Hand::Move(4.0, 4.0),
                Hand::Up(4.0, 4.0),
                Hand::Left,
            ]
        );
        for step in 0..1000 {
            hands.moves(f64::from(step), 0.0);
            hands.button(step % 2 == 0);
        }
        assert_eq!(did(&mut hands, false).len(), MOST_HANDS);
    }

    #[test]
    fn two_servers_and_two_profiles_share_nothing() {
        let folder = Path::new("/kept");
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
        let server = Profile::folder_of(folder, "server-1");
        assert_eq!(path, server.join(format!("{number:032x}")));
        assert_ne!(server, Profile::folder_of(folder, "server-2"));
        assert!(matches!(others[3], Profile::Incognito(_)));
    }

    #[test]
    fn what_is_marked_as_gone_is_found_again() {
        let there = tempfile::tempdir().expect("a folder");
        let folders = ["one", "two"].map(|id| {
            let Profile::Kept(folder, _) = Profile::new(there.path(), "server-1", id) else {
                panic!("kept")
            };
            std::fs::create_dir_all(folder.join("data")).expect("a folder");
            folder
        });
        let server = Profile::folder_of(there.path(), "server-1");
        assert!(all_gone(there.path()).is_empty());
        // As a Finder leaves it, that looked in there.
        std::fs::write(server.join(".DS_Store"), "").expect("a file");
        let (marked, all_are) = mark_gone(&server);
        assert_eq!(marked.len(), 2);
        all_are.expect("marked");
        assert_eq!(all_gone(there.path()).len(), 2);
        remove_profile(&folders[0]).expect("removed");
        assert!(server.exists() && !folders[0].exists());
        remove_profile(&folders[1]).expect("removed");
        assert!(!folders[1].exists() && all_gone(there.path()).is_empty());
        std::fs::remove_file(server.join(".DS_Store")).expect("removed");
        remove_profile(&folders[1]).expect("nothing to do");
        assert!(!server.exists() && mark_gone(&server).0.is_empty());
    }

    #[test]
    fn a_profile_of_the_first_version_comes_into_the_folder_of_its_server() {
        let there = tempfile::tempdir().expect("a folder");
        let profile = Profile::new(there.path(), "server-1", "default");
        let Profile::Kept(folder, number) = &profile else {
            panic!("kept")
        };
        let flat = there.path().join(format!("{number:032x}"));
        std::fs::create_dir_all(flat.join("data")).expect("a folder");
        Profile::new(there.path(), "server-2", "default").bring_over();
        assert!(flat.exists());
        profile.bring_over();
        assert!(!flat.exists() && folder.join("data").exists());
        profile.bring_over();
        assert!(folder.join("data").exists());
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
