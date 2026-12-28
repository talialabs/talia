//! talia: a tab of a browser. Not wry's: nothing of a [`crate::WebView`] is used here, since a tab
//! hears more of its page than wry says (failures, questions, sign-in, files) and answers later.
//!
//! What a page does is hostile until shown otherwise. Nothing here grows with it: where the page is
//! is told once until it is asked for, of most news only the last counts, new tabs and downloads
//! have a limit, and no handler listens to it. The one script of ours in every page, `pinch.js`, has a
//! world of its own and tells nobody anything.
//!
//! AppKit calls all of it on the main thread. No block of WebKit's is called, and no value of
//! ours dropped, while one of the cells here is borrowed: either may lead back into this file.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::{NonNull, null_mut};
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, Message, available, define_class, msg_send, sel};
use objc2_app_kit::{
  NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
  NSAutoresizingMaskOptions, NSEvent, NSEventModifierFlags, NSEventType, NSMenu, NSPasteboard, NSPasteboardNameDrag,
  NSResponder, NSUserInterfaceItemIdentification, NSView, NSWindow,
};
use objc2_foundation::{
  MainThreadMarker, NSArray, NSDate, NSDictionary, NSError, NSHTTPCookie, NSHTTPCookieDomain,
  NSHTTPCookieExpires, NSHTTPCookieName, NSHTTPCookiePath, NSHTTPCookiePropertyKey, NSHTTPCookieSecure,
  NSHTTPCookieValue, NSHTTPURLResponse, NSInteger, NSMutableCopying, NSMutableDictionary,
  NSKeyValueChangeKey, NSKeyValueObservingOptions, NSMutableSet, NSObjectNSKeyValueObserverRegistration,
  NSObjectProtocol, NSPoint, NSRect, NSRunLoop, NSRunLoopCommonModes, NSSet, NSSize, NSString, NSTimer, NSURL,
  NSURLAuthenticationChallenge, NSURLAuthenticationMethodDefault, NSURLAuthenticationMethodHTTPBasic,
  NSURLAuthenticationMethodHTTPDigest, NSURLAuthenticationMethodNTLM, NSURLCredential,
  NSURLCredentialPersistence, NSURLRequest, NSURLResponse, NSURLSessionAuthChallengeDisposition,
  NSUUID, NSUndoManager, ns_string,
};
use objc2_web_kit::{
  WKAudiovisualMediaTypes, WKContentWorld, WKDownload, WKDownloadDelegate, WKDownloadRedirectPolicy, WKFindConfiguration,
  WKFindResult, WKFrameInfo, WKHTTPCookieStore, WKMediaCaptureType, WKNavigation, WKNavigationAction,
  WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse, WKNavigationResponsePolicy,
  WKNavigationType, WKOpenPanelParameters, WKPermissionDecision, WKSecurityOrigin, WKUIDelegate, WKUserContentController,
  WKUserScript, WKUserScriptInjectionTime,
  WKWebView, WKWebViewConfiguration, WKWebsiteDataStore, WKWebsiteDataTypeDiskCache,
  WKWebsiteDataTypeFetchCache, WKWebsiteDataTypeMemoryCache, WKWindowFeatures,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub use super::drive::{Button, MenuEdit, Point, Press, Scripts, Stroke};
pub use super::frame::Frame;
pub use super::mark::Mark;
use super::drive::{Away, Drive, Opens};
use super::far::{Decision, Far};
pub use super::far::{Lead, Names, Rules};

/// Tabs that pages opened and nobody has asked for yet.
const MOST_NEW: usize = 8;
/// New tabs that a page may ask for in one second: one press can stand for many.
const MOST_OPENED: u32 = 4;
const MOST_DOWNLOADS: usize = 20;
const LARGEST_DOWNLOAD: u64 = 1024 * 1024 * 1024;
const MOST_NEWS: usize = 100;
/// Seconds from one word on where a tab is to the next.
const PACE: f64 = 0.05;
/// How often a running download is measured, in seconds.
const MEASURES: f64 = 0.25;
/// Signs of a title, an address or a question that are passed on.
const LONGEST_TITLE: usize = 512;
const LONGEST_ADDRESS: usize = 16384;
const LONGEST_QUESTION: usize = 4096;
/// A click that a script made up has none of the person's before it.
const PRESS_COUNTS: Duration = Duration::from_secs(2);
/// Signs of an answer that the page's own scripts may have made.
const LONGEST_ANSWER: usize = 256 * 1024;
/// Sites tell a browser by this, and give one they do not know a page for old ones.
const NAME: &str = "Version/17.4 Safari/605.1.15";
/// The keys that say where a page is.
const PLACE: [&str; 5] = ["URL", "title", "loading", "canGoBack", "canGoForward"];

/// `_WKNavigationActionPolicyAllowWithoutTryingAppLink`: a link to a site whose program is on this
/// computer opens here, and not that program.
pub(super) const GOES_ON: WKNavigationActionPolicy =
  WKNavigationActionPolicy(WKNavigationActionPolicy::Allow.0 + 2);

/// Whose cookies and storage a tab has.
pub struct Store {
  data: Retained<WKWebsiteDataStore>,
  far: Option<Rc<Far>>,
}

/// What of a store is thrown away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clears {
  /// Everything but the caches.
  Cookies,
  Cache,
  All,
}

/// A cookie that a store is given ([`Store::import`]).
pub struct Cookie<'a> {
  pub name: &'a str,
  pub value: &'a str,
  /// Without a dot in front.
  pub host: &'a str,
  pub is_for_domain: bool,
  pub path: &'a str,
  pub is_secure: bool,
  pub is_http_only: bool,
  /// Seconds since 1970.
  pub expires: Option<f64>,
  /// `lax`, `strict`, or none where other sites may have it sent.
  pub same_site: Option<&'static str>,
}

impl Cookie<'_> {
  fn made(&self) -> Option<Retained<NSHTTPCookie>> {
    let domain = if self.is_for_domain {
      format!(".{}", self.host)
    } else {
      self.host.to_owned()
    };
    let properties = NSMutableDictionary::<NSHTTPCookiePropertyKey, AnyObject>::new();
    let yes = ns_string!("TRUE");
    // SAFETY: each is a string or a date, which is what Foundation documents for its key.
    unsafe {
      properties.insert(NSHTTPCookieName, &*NSString::from_str(self.name));
      properties.insert(NSHTTPCookieValue, &*NSString::from_str(self.value));
      properties.insert(NSHTTPCookieDomain, &*NSString::from_str(&domain));
      properties.insert(NSHTTPCookiePath, &*NSString::from_str(self.path));
      // Any word there, "FALSE" too, makes it secure.
      if self.is_secure {
        properties.insert(NSHTTPCookieSecure, yes);
      }
      if self.is_http_only {
        properties.insert(ns_string!("HttpOnly"), yes);
      }
      if let Some(expires) = self.expires {
        properties.insert(NSHTTPCookieExpires, &*NSDate::dateWithTimeIntervalSince1970(expires));
      }
      if let Some(same_site) = self.same_site {
        properties.insert(ns_string!("SameSite"), &*NSString::from_str(same_site));
      }
      NSHTTPCookie::cookieWithProperties(&properties)
    }
  }
}

/// The cookies that a store has not answered for, and what follows then.
struct Importing<F: FnOnce()> {
  open: Cell<usize>,
  then: Cell<Option<F>>,
}

impl<F: FnOnce()> Importing<F> {
  /// One is there. With the last it goes on.
  fn has_one(&self) {
    self.open.set(self.open.get().saturating_sub(1));
    let then = if self.open.get() == 0 { self.then.take() } else { None };
    if let Some(then) = then {
      then();
    }
  }
}

impl Store {
  /// Puts these in, and then says which could not be made, by their place. By then they are on the
  /// disk, where macOS has a way to ask for that.
  pub fn import<'a>(&self, cookies: impl IntoIterator<Item = Cookie<'a>>, done: impl FnOnce(Vec<usize>) + 'static) {
    let mut refused = Vec::new();
    let mut made = Vec::new();
    for (at, cookie) in cookies.into_iter().enumerate() {
      match cookie.made() {
        Some(cookie) => made.push(cookie),
        None => refused.push(at),
      }
    }
    // SAFETY: a `Store` is only made on the main thread, and does not leave it.
    let store = unsafe { self.data.httpCookieStore() };
    let written = store.clone();
    let importing = Rc::new(Importing {
      // One more, so that it does not end before all were given.
      open: Cell::new(made.len() + 1),
      then: Cell::new(Some(move || writes_down(&written, move || done(refused)))),
    });
    for cookie in &made {
      let importing = Rc::clone(&importing);
      let one = RcBlock::new(move || importing.has_one());
      // SAFETY: WebKit calls the block once, on this thread.
      unsafe { store.setCookie_completionHandler(cookie, Some(&one)) };
    }
    importing.has_one();
  }
}

/// WebKit keeps what is new in memory for a moment: an app that is quit then would lose it. There is no
/// public word for "now", so it is asked whether this macOS knows WebKit's own.
fn writes_down(store: &WKHTTPCookieStore, then: impl FnOnce() + 'static) {
  let flush = sel!(_flushCookiesToDiskWithCompletionHandler:);
  if !store.respondsToSelector(flush) {
    return then();
  }
  let then = Cell::new(Some(then));
  let done = RcBlock::new(move || {
    if let Some(then) = then.take() {
      then();
    }
  });
  let done: &DynBlock<dyn Fn()> = &done;
  // SAFETY: it is there, and takes one block without arguments, which WebKit calls on this thread.
  unsafe {
    let _: () = msg_send![store, _flushCookiesToDiskWithCompletionHandler: done];
  }
}

impl Store {
  /// Whether macOS keeps any here ([`Store::kept`]).
  #[must_use]
  pub fn is_kept() -> bool {
    available!(macos = 14.0)
  }

  /// The one that macOS keeps under this number. None before macOS 14, which has no such.
  #[must_use]
  pub fn kept(number: [u8; 16]) -> Option<Self> {
    let mtm = MainThreadMarker::new()?;
    if !available!(macos = 14.0) || number == [0; 16] {
      return None;
    }
    let id = NSUUID::from_bytes(number);
    Some(Self::with(unsafe {
      WKWebsiteDataStore::dataStoreForIdentifier(&id, mtm)
    }))
  }

  fn with(data: Retained<WKWebsiteDataStore>) -> Self {
    Self { data, far: None }
  }

  /// Whether macOS lets its tabs go to `localhost` of another computer ([`Store::door`]).
  #[must_use]
  pub fn takes_door() -> bool {
    super::far::takes_proxy()
  }

  /// What `localhost` is for its tabs: that of another computer unless `is_here`.
  #[must_use]
  pub fn of_another(mut self, names: impl Names + 'static, rules: Rules, is_here: bool) -> Self {
    self.far = Some(Rc::new(Far::new(&self.data, Box::new(names), rules, is_here)));
    self
  }

  /// See [`Store::of_another`].
  pub fn is_here(&self, is: bool) {
    if let Some(far) = &self.far {
      far.is_here(&self.data, is);
    }
  }

  /// The answer to [`Said::Local`] of this number: `socks5://name:key@host:port`, or none.
  pub fn door(&self, wish: u64, address: Option<&str>) {
    if let Some(far) = &self.far {
      far.door(&self.data, wish, address);
    }
  }

  /// One that is in memory only, and gone with the last tab that has it.
  #[must_use]
  pub fn passing() -> Option<Self> {
    let mtm = MainThreadMarker::new()?;
    Some(Self::with(unsafe {
      WKWebsiteDataStore::nonPersistentDataStore(mtm)
    }))
  }

  pub fn clear(&self, what: Clears) {
    let Some(mtm) = MainThreadMarker::new() else {
      return;
    };
    let all = unsafe { WKWebsiteDataStore::allWebsiteDataTypes(mtm) };
    let caches = unsafe {
      [
        WKWebsiteDataTypeDiskCache,
        WKWebsiteDataTypeMemoryCache,
        WKWebsiteDataTypeFetchCache,
      ]
    };
    let types = NSMutableSet::<NSString>::new();
    for one in all.iter() {
      let is_cache = caches.iter().any(|cache| **cache == *one);
      if what == Clears::All || is_cache == (what == Clears::Cache) {
        types.addObject(&one);
      }
    }
    unsafe {
      self.data.removeDataOfTypes_modifiedSince_completionHandler(
        &types,
        &NSDate::distantPast(),
        &RcBlock::new(|| {}),
      );
    }
  }

  /// Takes away the one that macOS keeps under this number, and says so. macOS refuses while a tab has
  /// it, or did a moment ago: `tries` says after how many seconds it is asked again, each time only
  /// when it is `wanted` still.
  pub fn forget(
    number: [u8; 16],
    tries: &'static [f64],
    wanted: impl Fn() -> bool + 'static,
    gone: impl Fn() + 'static,
  ) {
    if available!(macos = 14.0) && number != [0; 16] {
      forgets(number, tries, Rc::new(wanted), Rc::new(gone));
    }
  }
}

fn forgets(
  number: [u8; 16],
  tries: &'static [f64],
  wanted: Rc<dyn Fn() -> bool>,
  gone: Rc<dyn Fn()>,
) {
  let Some((&after, rest)) = tries.split_first() else {
    return;
  };
  let _ = once(after, move || {
    let Some(mtm) = MainThreadMarker::new().filter(|_| wanted()) else {
      return;
    };
    let (wanted, gone) = (Rc::clone(&wanted), Rc::clone(&gone));
    let done = RcBlock::new(move |error: *mut NSError| {
      if error.is_null() {
        gone();
      } else {
        forgets(number, rest, Rc::clone(&wanted), Rc::clone(&gone));
      }
    });
    let id = NSUUID::from_bytes(number);
    // SAFETY: `once` is only for macOS 14 here, which has it; WebKit calls the block on this thread.
    unsafe {
      WKWebsiteDataStore::removeDataStoreForIdentifier_completionHandler(&id, &done, mtm);
    }
  });
}

/// A timer that also runs while a menu is open or the window is made larger.
pub(super) fn timer(every: f64, repeats: bool, does: impl Fn() + 'static) -> Retained<NSTimer> {
  let does = RcBlock::new(move |_: NonNull<NSTimer>| does());
  // SAFETY: it is of the main thread's loop, and so is all that the block has.
  unsafe {
    let timer = NSTimer::timerWithTimeInterval_repeats_block(every, repeats, &does);
    NSRunLoop::mainRunLoop().addTimer_forMode(&timer, NSRunLoopCommonModes);
    timer
  }
}

pub(super) fn once(after: f64, does: impl Fn() + 'static) -> Retained<NSTimer> {
  timer(after, false, does)
}

/// The folder that downloads come into, each under a number of ours.
pub struct Downloads {
  folder: PathBuf,
  next: Cell<u32>,
  there: Cell<usize>,
}

impl Downloads {
  #[must_use]
  pub fn new(folder: &Path) -> Rc<Self> {
    Rc::new(Self {
      folder: folder.to_owned(),
      next: Cell::new(1),
      there: Cell::new(0),
    })
  }

  fn file(self: &Rc<Self>) -> Option<File> {
    if self.there.get() >= MOST_DOWNLOADS {
      return None;
    }
    self.there.set(self.there.get() + 1);
    let number = self.next.replace(self.next.get() + 1);
    Some(File {
      path: self.folder.join(number.to_string()),
      of: Rc::clone(self),
    })
  }
}

/// A file that a page downloaded. It is there as long as this is.
pub struct File {
  path: PathBuf,
  of: Rc<Downloads>,
}

impl File {
  #[must_use]
  pub fn path(&self) -> &Path {
    &self.path
  }

  fn size(&self) -> u64 {
    std::fs::metadata(&self.path).map_or(0, |file| file.len())
  }
}

impl Drop for File {
  fn drop(&mut self) {
    let _ = std::fs::remove_file(&self.path);
    self.of.there.set(self.of.there.get() - 1);
  }
}

/// What a page began to download.
#[derive(Clone, Default)]
pub struct Fetched {
  pub name: String,
  pub url: String,
  /// From its beginning to its end.
  pub took: Duration,
}

/// What a tab says.
pub enum Said {
  At {
    /// How many loads were begun until now.
    begun: u32,
    url: String,
    title: String,
    loading: bool,
    back: bool,
    forward: bool,
  },
  Failed {
    begun: u32,
    url: String,
    /// The domain of the `NSError`.
    kind: String,
    code: i64,
    words: String,
  },
  Crashed(u32),
  Popup {
    tab: Tab,
    /// It asked for a window of its own, as one to sign in is.
    is_window: bool,
    by_agent: bool,
  },
  /// The address, and whether an agent pressed there.
  Opens(String, bool),
  Closed,
  Asks {
    kind: &'static str,
    message: String,
    default: String,
  },
  Asked,
  SignIn {
    host: String,
    realm: String,
    again: bool,
  },
  SignedIn,
  Files(bool),
  Filed,
  Downloaded {
    what: Fetched,
    size: u64,
    file: File,
  },
  Broken(Fetched),
  /// Whether the words are in the page.
  Found(bool),
  /// It goes to `localhost` of the other computer and waits for [`Store::door`]. Without rules that
  /// keep others out it takes none.
  Local {
    wish: u64,
    is_guarded: bool,
  },
  /// The door of this wish is not used any more.
  Free(u64),
  /// Words of the script of a tab that is driven, for [`Tab::replies`].
  Words(u64, String),
  /// What came of [`Tab::runs`].
  Ran(u64, Result<String, String>),
  /// A PNG in base64, of [`Tab::pictures`].
  Pictured(u64, Result<String, String>),
  /// What [`Tab::frame`] got.
  Frame(Option<Frame>),
  /// What [`Tab::shot`] got.
  Shot(Option<Frame>),
  /// What came of [`Tab::looks`].
  Looked(u64, Result<String, String>),
  /// A page begins to load in a tab that is driven, and is there.
  Begun {
    begun: u32,
    url: String,
  },
  Came {
    begun: u32,
    url: String,
    status: Option<u16>,
    back: bool,
    forward: bool,
  },
  /// What this load leads to is a file.
  Fetches(u32),
}

impl Said {
  /// Of these only the last of a kind counts.
  fn kind(&self) -> Option<u8> {
    Some(match self {
      Self::Failed { .. } => 0,
      Self::Crashed(_) => 1,
      Self::Closed => 2,
      Self::Asks { .. } | Self::Asked => 3,
      Self::SignIn { .. } | Self::SignedIn => 4,
      Self::Files(_) | Self::Filed => 5,
      Self::Broken(_) => 6,
      Self::Found(_) => 7,
      Self::Local { .. } => 8,
      Self::Free(_) => 9,
      Self::At { .. }
      | Self::Popup { .. }
      | Self::Opens(..)
      | Self::Downloaded { .. }
      | Self::Words(..)
      | Self::Ran(..)
      | Self::Pictured(..)
      | Self::Frame(_)
      | Self::Shot(_)
      | Self::Looked(..)
      | Self::Begun { .. }
      | Self::Fetches(_)
      | Self::Came { .. } => return None,
    })
  }
}

enum Question {
  Alert(RcBlock<dyn Fn()>),
  /// `confirm` and `beforeunload`.
  Confirm(RcBlock<dyn Fn(Bool)>),
  Prompt(RcBlock<dyn Fn(*mut NSString)>),
}

type SignsIn = RcBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>;
type Chooses = RcBlock<dyn Fn(*mut NSArray<NSURL>)>;

thread_local! {
  /// How many tabs of pages nobody has asked for yet.
  static NEW: Cell<usize> = const { Cell::new(0) };
}

/// Counts as such a tab.
struct New;

impl New {
  fn one_more() -> Option<Self> {
    let new = NEW.get();
    if new >= MOST_NEW {
      return None;
    }
    NEW.set(new + 1);
    Some(Self)
  }
}

impl Drop for New {
  fn drop(&mut self) {
    let _ = NEW.try_with(|new| new.set(new.get().saturating_sub(1)));
  }
}

struct Running {
  download: Retained<WKDownload>,
  /// It comes from the other computer.
  is_there: bool,
  /// WebKit does not keep it.
  _delegate: Retained<Load>,
}

pub(super) struct State {
  store: Rc<Store>,
  downloads: Rc<Downloads>,
  wakes: Rc<dyn Fn()>,
  said: RefCell<Vec<Said>>,
  /// Where it is has changed since it was asked, and that is said soon.
  moved: Cell<bool>,
  waits: Cell<bool>,
  begun: Cell<u32>,
  question: RefCell<Option<Question>>,
  sign_in: RefCell<Option<SignsIn>>,
  chooser: RefCell<Option<Chooses>>,
  running: RefCell<Vec<Running>>,
  opened: Cell<(Option<Instant>, u32)>,
  pressed: Cell<Option<Instant>>,
  looked: Looked,
  /// When somebody pressed here last, whatever became of it.
  hand: Cell<Option<Instant>>,
  new: Cell<Option<New>>,
  ended: Cell<bool>,
  /// The page that is there, not the one that is to come, is of the other computer.
  pub(super) is_there: Cell<bool>,
  /// The rules do not hold yet, and it is to go here once they do.
  waits_for: RefCell<Option<String>>,
  keeps_rules: Cell<bool>,
  /// The app's own element has the keyboard with the page.
  has_keys: Cell<bool>,
  /// The app is asked whether a key is its own, and whether it left it.
  offers: Cell<bool>,
  left: Cell<bool>,
  /// What ⌘Z takes back in this page. The window's own would be shared by all tabs.
  undo: OnceCell<Retained<NSUndoManager>>,
  /// The key that the page was given last. The very same comes again when the page left it.
  given: RefCell<Option<Retained<NSEvent>>>,
  drive: OnceCell<Rc<Drive>>,
  /// Where the app's scripts are apart from the page's. WebKit forgets a world that nobody holds, with all
  /// that a script left in it.
  world: OnceCell<Retained<WKContentWorld>>,
  away: Away,
}

fn cut(words: &str, most: usize) -> String {
  words.chars().take(most).collect()
}

fn text(words: Option<Retained<NSString>>, most: usize) -> String {
  words.map_or_else(String::new, |words| cut(&words.to_string(), most))
}

/// All of it: where it leads is judged by this, and a page can put its host as far back as it likes.
/// Only what the app is told is [cut].
pub(super) fn address(url: Option<Retained<NSURL>>) -> String {
  url.and_then(|url| url.absoluteString()).map_or_else(String::new, |url| url.to_string())
}

fn begins(address: &str, scheme: &str) -> bool {
  let start = address.as_bytes().get(..scheme.len());
  start.is_some_and(|start| start.eq_ignore_ascii_case(scheme.as_bytes()))
}

fn is_web(address: &str) -> bool {
  begins(address, "http://") || begins(address, "https://")
}

/// Never to another program's addresses, nor to a file.
fn may_go(address: &str) -> bool {
  is_web(address) || ["about:", "blob:", "data:"].iter().any(|one| begins(address, one))
}

/// When the app ran a script last in a tab, or in one of those that opened one another. They share a process, and
/// WebKit takes such a script for a press of the person's in all of it.
type Looked = Rc<Cell<Option<Instant>>>;

impl State {
  fn new(store: &Rc<Store>, downloads: &Rc<Downloads>, wakes: &Rc<dyn Fn()>, looked: Looked) -> Rc<Self> {
    Rc::new(Self {
      store: Rc::clone(store),
      downloads: Rc::clone(downloads),
      wakes: Rc::clone(wakes),
      said: RefCell::default(),
      moved: Cell::new(false),
      waits: Cell::new(false),
      begun: Cell::new(0),
      question: RefCell::default(),
      sign_in: RefCell::default(),
      chooser: RefCell::default(),
      running: RefCell::default(),
      opened: Cell::new((None, 0)),
      pressed: Cell::new(None),
      looked,
      hand: Cell::new(None),
      new: Cell::new(None),
      ended: Cell::new(false),
      is_there: Cell::new(false),
      waits_for: RefCell::default(),
      keeps_rules: Cell::new(false),
      has_keys: Cell::new(false),
      undo: OnceCell::new(),
      offers: Cell::new(false),
      left: Cell::new(false),
      given: RefCell::default(),
      drive: OnceCell::new(),
      world: OnceCell::new(),
      away: Away::default(),
    })
  }

  /// The page's process is no more.
  pub(super) fn crashed(&self) {
    self.answers(false, "");
    self.gives(&[]);
    self.signs_in(None);
    if let Some(drive) = self.drive.get() {
      drive.ended();
    }
    self.say(Said::Crashed(self.begun.get()));
  }

  pub(super) fn say(&self, news: Said) {
    if self.ended.get() {
      return;
    }
    let mut old = Vec::new();
    {
      let mut said = self.said.borrow_mut();
      if let Some(kind) = news.kind() {
        let all = std::mem::take(&mut *said);
        let (same, rest) = all.into_iter().partition(|one| one.kind() == Some(kind));
        *said = rest;
        old = same;
      }
      if matches!(news, Said::Opens(..)) && said.len() >= MOST_NEWS {
        return;
      }
      said.push(news);
    }
    drop(old);
    (self.wakes)();
  }

  /// A page may change its title without an end: it is told at the pace of ours.
  fn moves(self: &Rc<Self>) {
    self.moved.set(true);
    if self.ended.get() || self.waits.replace(true) {
      return;
    }
    let state = Rc::downgrade(self);
    let _ = once(PACE, move || {
      if let Some(state) = state.upgrade() {
        state.waits.set(false);
        if !state.ended.get() {
          (state.wakes)();
        }
      }
    });
  }

  /// A question of the page, or of a server for it, waits. What is typed then is not meant for the
  /// page, and it would come out once the answer is there.
  fn holds(&self) -> bool {
    self.question.borrow().is_some() || self.sign_in.borrow().is_some()
  }

  fn asks(&self, question: Question, kind: &'static str, message: &NSString, default: Option<&NSString>) {
    self.answers(false, "");
    if self.ended.get() {
      return answer(question, false, "");
    }
    self.question.replace(Some(question));
    self.say(Said::Asks {
      kind,
      message: cut(&message.to_string(), LONGEST_QUESTION),
      default: default.map_or_else(String::new, |words| cut(&words.to_string(), LONGEST_QUESTION)),
    });
  }

  fn answers(&self, accepts: bool, words: &str) {
    let question = self.question.take();
    if let Some(question) = question {
      answer(question, accepts, words);
      self.say(Said::Asked);
    }
  }

  fn signs_in(&self, with: Option<(&str, &str)>) {
    let sign_in = self.sign_in.take();
    if let Some(sign_in) = sign_in {
      let credential = with.map(|(name, password)| {
        NSURLCredential::credentialWithUser_password_persistence(
          &NSString::from_str(name),
          &NSString::from_str(password),
          NSURLCredentialPersistence::ForSession,
        )
      });
      // Without one it goes on, to what the server says to those it does not know. Ours is there until
      // WebKit has taken it: the pointer alone does not keep it.
      let pointer = credential.as_ref().map_or(null_mut(), |one| Retained::as_ptr(one).cast_mut());
      sign_in.call((NSURLSessionAuthChallengeDisposition::UseCredential, pointer));
      drop(credential);
      self.say(Said::SignedIn);
    }
  }

  fn gives(&self, files: &[PathBuf]) {
    let chooser = self.chooser.take();
    if let Some(chooser) = chooser {
      let files: Vec<_> = files
        .iter()
        .map(|file| NSURL::fileURLWithPath(&NSString::from_str(&file.to_string_lossy())))
        .collect();
      if files.is_empty() {
        chooser.call((null_mut(),));
      } else {
        let files = NSArray::from_retained_slice(&files);
        chooser.call((Retained::as_ptr(&files).cast_mut(),));
      }
      self.say(Said::Filed);
    }
  }

  fn may_open(&self) -> bool {
    let now = Instant::now();
    let (since, count) = match self.opened.get() {
      (Some(since), count) if now.duration_since(since) < Duration::from_secs(1) => (since, count),
      _ => (now, 0),
    };
    self.opened.set((Some(since), count + 1));
    count < MOST_OPENED
  }

  /// Whether an agent, and not the person, did the last thing here.
  fn is_agents(&self) -> bool {
    self.drive.get().is_some_and(|drive| drive.is_agents())
  }

  /// The person or an agent pressed.
  fn is_pressed(&self) {
    self.pressed.set(Some(Instant::now()));
    self.hand.set(self.pressed.get());
  }

  /// Whether what WebKit takes for the work of a press may be that of a script of the app's. A page can hold one
  /// up, and what it does later for it, until it likes: so only a press that came after the last one counts.
  fn is_unasked(&self) -> bool {
    let looked = self.looked.get();
    looked.is_some_and(|looked| self.hand.get().is_none_or(|at| at <= looked))
  }

  /// One press of the person's, once.
  fn takes_press(&self) -> bool {
    { self.pressed.take() }.is_some_and(|at| at.elapsed() < PRESS_COUNTS)
  }

  fn failed(&self, error: &NSError) {
    let (kind, code) = (error.domain().to_string(), error.code());
    // A load that another one or a download took the place of is no failure.
    let is_none = match kind.as_str() {
      "NSURLErrorDomain" => code == -999,
      "WebKitErrorDomain" => matches!(code, 102 | 204),
      _ => false,
    };
    if is_none {
      return;
    }
    self.signs_in(None);
    let url = error
      .userInfo()
      .objectForKey(ns_string!("NSErrorFailingURLStringKey"))
      .and_then(|url| url.downcast::<NSString>().ok());
    self.say(Said::Failed {
      begun: self.begun.get(),
      url: self.shown(&url.map_or_else(String::new, |url| url.to_string())),
      kind,
      code: code as i64,
      words: cut(&error.localizedDescription().to_string(), LONGEST_TITLE),
    });
  }

  fn far(&self) -> Option<&Rc<Far>> {
    self.store.far.as_ref()
  }

  fn leads(&self, address: &str) -> Lead {
    self.far().map_or(Lead::Elsewhere, |far| far.leads(address))
  }

  /// The address as the app knows it. It is only to be shown, and may not be all of it.
  fn shown(&self, address: &str) -> String {
    let own = self.far().and_then(|far| far.shown(address));
    cut(own.as_deref().unwrap_or(address), LONGEST_ADDRESS)
  }

  /// Whether a download that began at `first` may go on from `from` to `to`, where it is led.
  fn follows(&self, first: &str, from: &str, to: &str) -> bool {
    is_web(to) && self.far().is_none_or(|far| far.follows(first, from, to))
  }

  /// This address of the other computer was not loaded, and WebKit does not say so.
  pub(super) fn goes_not(self: &Rc<Self>, address: &str) {
    self.begun.set(self.begun.get().wrapping_add(1));
    self.say(Said::Failed {
      begun: self.begun.get(),
      url: self.shown(address),
      kind: "NSURLErrorDomain".to_owned(),
      code: -1004,
      words: "Could not connect to the server.".to_owned(),
    });
    self.moves();
  }

  fn downloads_it(self: &Rc<Self>, download: &Retained<WKDownload>, mtm: MainThreadMarker) {
    let request = unsafe { download.originalRequest() };
    let url = request.and_then(|request| request.URL());
    let from = address(url.clone());
    let last = url.and_then(|url| url.lastPathComponent());
    let name = text(last, LONGEST_TITLE);
    let what = Fetched {
      name,
      url: self.shown(&from),
      ..Fetched::default()
    };
    let file = if self.ended.get() { None } else { self.downloads.file() };
    let Some(file) = file else {
      unsafe { download.cancel(None) };
      self.say(Said::Broken(what));
      return;
    };
    let delegate = Load::new(mtm, self, file, what);
    unsafe { download.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };
    self.running.borrow_mut().push(Running {
      download: download.clone(),
      is_there: self.leads(&from) == Lead::There,
      _delegate: delegate,
    });
  }

  pub(super) fn loads_there(&self) -> bool {
    self.running.borrow().iter().any(|one| one.is_there)
  }

  /// This download is over.
  fn ends(&self, load: &Load) -> Option<Running> {
    let mut running = self.running.borrow_mut();
    let at = { running.iter() }.position(|one| std::ptr::eq(&*one._delegate, load))?;
    Some(running.swap_remove(at))
  }
}

/// Turns the round corners of a view of Rune's the right way up.
///
/// Rune cuts them out with a layer that it makes when the view is first shown. It asks then whether the
/// view's own layer counts from the top, and that says no until it is in the window: so the corners
/// meant for the lower edge are cut from the upper one, until the size changes.
///
/// False while the layer still says no: then it is to be asked for once more.
#[must_use]
pub fn turns_corners(place: &impl HasWindowHandle) -> bool {
  let Ok(handle) = place.window_handle() else {
    return true;
  };
  let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
    return true;
  };
  // SAFETY: the handle is of a view that is there as long as `place` is borrowed.
  let place: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
  // SAFETY: of a view, the one it is in; asked on the main thread, where a handle of AppKit's is.
  let around = unsafe { place.superview() };
  let mut is_done = true;
  for view in [Some(place), around.as_deref()].into_iter().flatten() {
    // SAFETY: a layer has these since macOS 10.6, and gives them on the main thread.
    unsafe {
      let layer: Option<Retained<AnyObject>> = msg_send![view, layer];
      let Some(layer) = layer else { continue };
      let mask: Option<Retained<AnyObject>> = msg_send![&layer, mask];
      let Some(mask) = mask else { continue };
      let from_top: bool = msg_send![&layer, contentsAreFlipped];
      let is_turned: bool = msg_send![&mask, isGeometryFlipped];
      if from_top && is_turned {
        let () = msg_send![&mask, setGeometryFlipped: false];
      }
      is_done &= from_top;
    }
  }
  is_done
}

fn answer(question: Question, accepts: bool, words: &str) {
  match question {
    Question::Alert(done) => done.call(()),
    Question::Confirm(done) => done.call((Bool::new(accepts),)),
    Question::Prompt(done) if accepts => {
      let words = NSString::from_str(words);
      done.call((Retained::as_ptr(&words).cast_mut(),));
    }
    Question::Prompt(done) => done.call((null_mut(),)),
  }
}

struct LoadIvars {
  state: Rc<State>,
  file: RefCell<Option<File>>,
  what: RefCell<Fetched>,
  began: Instant,
  measures: OnceCell<Retained<NSTimer>>,
}

define_class!(
  /// Hears of one download.
  #[unsafe(super(NSObject))]
  #[thread_kind = MainThreadOnly]
  #[name = "TaliaLoad"]
  #[ivars = LoadIvars]
  struct Load;

  unsafe impl NSObjectProtocol for Load {}

  unsafe impl WKDownloadDelegate for Load {
    #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
    fn decides(
      &self,
      _download: &WKDownload,
      response: &NSURLResponse,
      name: &NSString,
      done: &DynBlock<dyn Fn(*mut NSURL)>,
    ) {
      {
        let mut what = self.ivars().what.borrow_mut();
        what.name = cut(&name.to_string(), LONGEST_TITLE);
        let url = address(response.URL());
        if !url.is_empty() {
          what.url = self.ivars().state.shown(&url);
        }
      }
      // Under a number of ours: the page's name is only words until the person saves it.
      let path = self.ivars().file.borrow().as_ref().map(|file| file.path.clone());
      match path {
        Some(path) => {
          let to = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
          done.call((Retained::as_ptr(&to).cast_mut(),));
        }
        None => done.call((null_mut(),)),
      }
    }

    /// No rule and no question before a page goes on holds for this: a site could lead it to this
    /// computer's `localhost`.
    #[unsafe(method(download:willPerformHTTPRedirection:newRequest:decisionHandler:))]
    fn is_led(
      &self,
      download: &WKDownload,
      response: &NSHTTPURLResponse,
      request: &NSURLRequest,
      done: &DynBlock<dyn Fn(WKDownloadRedirectPolicy)>,
    ) {
      let first = unsafe { download.originalRequest() }.and_then(|request| request.URL());
      let (first, from, to) = (address(first), address(response.URL()), address(request.URL()));
      done.call((if self.ivars().state.follows(&first, &from, &to) {
        WKDownloadRedirectPolicy::Allow
      } else {
        WKDownloadRedirectPolicy::Cancel
      },));
    }

    #[unsafe(method(downloadDidFinish:))]
    fn finished(&self, _download: &WKDownload) {
      self.ended(true);
    }

    #[unsafe(method(download:didFailWithError:resumeData:))]
    fn failed(&self, _download: &WKDownload, _error: &NSError, _data: *mut AnyObject) {
      self.ended(false);
    }
  }
);

impl Load {
  fn new(mtm: MainThreadMarker, state: &Rc<State>, file: File, what: Fetched) -> Retained<Self> {
    let this = mtm.alloc::<Self>().set_ivars(LoadIvars {
      state: Rc::clone(state),
      file: RefCell::new(Some(file)),
      what: RefCell::new(what),
      began: Instant::now(),
      measures: OnceCell::new(),
    });
    let this: Retained<Self> = unsafe { msg_send![super(this), init] };
    let weak = objc2::rc::Weak::from_retained(&this);
    // Pages say how large a file is, or do not. What is on the disk counts.
    let measures = timer(MEASURES, true, move || {
      if let Some(load) = weak.load() {
        let size = load.ivars().file.borrow().as_ref().map_or(0, File::size);
        if size > LARGEST_DOWNLOAD {
          load.ended(false);
        }
      }
    });
    let _ = this.ivars().measures.set(measures);
    this
  }

  fn ended(&self, is_whole: bool) {
    let ivars = self.ivars();
    if let Some(timer) = ivars.measures.get() {
      timer.invalidate();
    }
    // It holds this one, which is not to go before the end.
    let running = ivars.state.ends(self);
    let Some(file) = ivars.file.take() else {
      return;
    };
    let what = Fetched {
      took: ivars.began.elapsed(),
      ..ivars.what.borrow().clone()
    };
    let size = file.size();
    if is_whole && size <= LARGEST_DOWNLOAD {
      ivars.state.say(Said::Downloaded { what, size, file });
    } else {
      if let Some(running) = &running {
        unsafe { running.download.cancel(None) };
      }
      drop(file);
      ivars.state.say(Said::Broken(what));
    }
    drop(running);
  }
}

/// A key that is no word: WebKit and the app both look at such.
struct Chord {
  sign: char,
  cmd: bool,
  ctrl: bool,
  alt: bool,
  shift: bool,
}

impl Chord {
  fn of(event: &NSEvent) -> Self {
    let flags = event.modifierFlags();
    let signs = event.charactersIgnoringModifiers();
    let sign = signs.and_then(|signs| signs.to_string().chars().next());
    Self {
      sign: sign.unwrap_or('\0').to_ascii_lowercase(),
      cmd: flags.contains(NSEventModifierFlags::Command),
      ctrl: flags.contains(NSEventModifierFlags::Control),
      alt: flags.contains(NSEventModifierFlags::Option),
      shift: flags.contains(NSEventModifierFlags::Shift),
    }
  }

  /// Quit, Hide, Hide Others, Minimize, Settings and the next window are the menu bar's, whatever a
  /// page would do with them.
  fn is_menus(&self) -> bool {
    self.cmd
      && !self.ctrl
      && !self.shift
      && (matches!(self.sign, 'q' | 'h') || !self.alt && matches!(self.sign, 'm' | ',' | '`'))
  }

  /// The tab's and the window's, wherever the app thinks the keyboard is.
  fn is_apps(&self) -> bool {
    let is_sign = if self.alt { self.sign == 'b' } else { matches!(self.sign, 'w' | 'n' | 'j') };
    self.cmd && !self.ctrl && !self.shift && is_sign
  }

  /// "Paste" for a text without its looks. The system has no such key for a web page.
  fn pastes_words(&self) -> bool {
    self.cmd && !self.ctrl && !self.alt && self.shift && self.sign == 'v'
  }

  /// The command of these keys for a text. WebKit has none for them: it leaves them to a menu bar.
  fn edits(&self) -> Option<Edit> {
    if !self.cmd || self.ctrl || self.alt {
      return None;
    }
    Some(match (self.sign, self.shift) {
      ('c', false) => Edit::Copy,
      ('x', false) => Edit::Cut,
      ('v', false) => Edit::Paste,
      ('a', false) => Edit::SelectAll,
      ('z', false) => Edit::Undo,
      ('z', true) => Edit::Redo,
      _ => return None,
    })
  }

  /// What edits a text, and the way through one.
  fn is_texts(&self) -> bool {
    self.cmd
      && !self.ctrl
      && !self.alt
      && (!self.shift || self.sign == 'z')
      && matches!(
        self.sign,
        'c' | 'v' | 'x' | 'a' | 'z' | '\r' | '\u{3}' | '\u{7f}' | '\u{8}' | '\u{f700}'..='\u{f703}' | '\u{f728}'
      )
  }
}

#[derive(Clone, Copy)]
pub(super) enum Edit {
  Copy,
  Cut,
  Paste,
  SelectAll,
  Undo,
  Redo,
}

/// The items of the page's menu that lead to a file or a window nobody has.
const NOT_IN_MENU: [&str; 7] = [
  "WKMenuItemIdentifierDownloadImage",
  "WKMenuItemIdentifierDownloadLinkedFile",
  "WKMenuItemIdentifierDownloadMedia",
  "WKMenuItemIdentifierOpenFrameInNewWindow",
  "WKMenuItemIdentifierToggleEnhancedFullScreen",
  "WKMenuItemIdentifierToggleFullScreen",
  "WKMenuItemIdentifierInspectElement",
];

define_class!(
  #[unsafe(super(WKWebView))]
  #[thread_kind = MainThreadOnly]
  #[name = "TaliaTabView"]
  #[ivars = Rc<State>]
  pub(super) struct View;

  unsafe impl NSObjectProtocol for View {}

  impl View {
    /// ⌘ and Ctrl with a key. The app's shortcuts go first, then the page, then the menu bar.
    #[unsafe(method(performKeyEquivalent:))]
    fn perform_key_equivalent(&self, event: &NSEvent) -> Bool {
      // The app may close the tab at this very key.
      let _there = self.retain();
      let state = self.ivars();
      let chord = Chord::of(event);
      let is_down = event.r#type() == NSEventType::KeyDown;
      if !is_down || !(chord.cmd || chord.ctrl) {
        return unsafe { msg_send![super(self), performKeyEquivalent: event] };
      }
      if self.came_back(event) {
        // The page has no use of its own for it. Not by the menu bar: its "Undo" is the app's.
        if let Some(edit) = chord.edits() {
          self.edits(edit);
          return Bool::YES;
        }
        return unsafe { msg_send![super(self), performKeyEquivalent: event] };
      }
      if chord.is_menus() {
        return Bool::NO;
      }
      let is_asked = chord.is_apps() || state.has_keys.get() && !chord.is_texts();
      if is_asked && self.offers(event) {
        return Bool::YES;
      }
      if state.holds() {
        return Bool::YES;
      }
      // Return on a link, with ⌘, is a press on it. A chord also comes while a field of the app's has the
      // keyboard.
      if state.has_keys.get() {
        state.is_pressed();
      }
      if chord.pastes_words() && self.respondsToSelector(sel!(pasteAsPlainText:)) {
        let (): () = unsafe { msg_send![self, pasteAsPlainText: None::<&AnyObject>] };
        return Bool::YES;
      }
      self.shifts(event);
      self.gives(event);
      unsafe { msg_send![super(self), performKeyEquivalent: event] }
    }

    /// The command that AppKit has for a chord it knows none for. WebKit sends it up from here and
    /// takes the chord for used unless it arrives at the very end, where WebKit has put an object to see
    /// that. Rune's view on the way there takes every command: so no chord that a page left ever came
    /// back, and ⌘C did nothing. So it goes straight to the end.
    #[unsafe(method(noop:))]
    fn no_command(&self, _sender: Option<&AnyObject>) {
      let mut last: Retained<NSResponder> = Retained::into_super(Retained::into_super(Retained::into_super(self.retain())));
      while let Some(next) = unsafe { last.nextResponder() } {
        last = next;
      }
      if !std::ptr::addr_eq(&*last, self) {
        let (): () = unsafe { msg_send![&last, doCommandBySelector: sel!(noop:)] };
      }
    }

    #[unsafe(method_id(undoManager))]
    fn undo_manager(&self) -> Option<Retained<NSUndoManager>> {
      Some(self.undoes())
    }

    /// "Undo" of the menu bar.
    #[unsafe(method(undo:))]
    fn undo(&self, _sender: Option<&AnyObject>) {
      self.edits(Edit::Undo);
    }

    #[unsafe(method(redo:))]
    fn redo(&self, _sender: Option<&AnyObject>) {
      self.edits(Edit::Redo);
    }

    #[unsafe(method(keyDown:))]
    fn key_down(&self, event: &NSEvent) {
      let _there = self.retain();
      let state = self.ivars();
      self.shifts(event);
      if state.drive.get().is_some_and(|drive| drive.types.get()) {
        state.is_pressed();
        return unsafe { msg_send![super(self), keyDown: event] };
      }
      if self.came_back(event) {
        return unsafe { msg_send![super(self), keyDown: event] };
      }
      // Out of the page, which keeps Tab and Escape.
      let is_escape = Chord::of(event).sign == '\u{1b}';
      if is_escape && event.modifierFlags().contains(NSEventModifierFlags::Shift) {
        self.offers(event);
        return;
      }
      if state.holds() {
        return;
      }
      state.is_pressed();
      self.gives(event);
      unsafe { msg_send![super(self), keyDown: event] }
    }

    #[unsafe(method(mouseDown:))]
    fn mouse_down(&self, event: &NSEvent) {
      self.shifts(event);
      self.person_presses();
      unsafe { msg_send![super(self), mouseDown: event] }
    }

    #[unsafe(method(mouseUp:))]
    fn mouse_up(&self, event: &NSEvent) {
      self.shifts(event);
      unsafe { msg_send![super(self), mouseUp: event] }
    }

    #[unsafe(method(otherMouseDown:))]
    fn other_mouse_down(&self, event: &NSEvent) {
      self.shifts(event);
      self.person_presses();
      unsafe { msg_send![super(self), otherMouseDown: event] }
    }

    #[unsafe(method(rightMouseDown:))]
    fn right_mouse_down(&self, event: &NSEvent) {
      self.shifts(event);
      if let Some(drive) = self.ivars().drive.get() {
        drive.presses.set(false);
      }
      // What is chosen in the menu then is the person's.
      self.ivars().hand.set(Some(Instant::now()));
      unsafe { msg_send![super(self), rightMouseDown: event] }
    }

    #[unsafe(method(acceptsFirstMouse:))]
    fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> Bool {
      Bool::YES
    }

    /// What an agent drags stays in the page, whose script drops it there: macOS would carry it to the
    /// person's pointer, and into whatever lies there.
    #[unsafe(method(beginDraggingSessionWithItems:event:source:))]
    fn begins_dragging(&self, items: &AnyObject, event: &NSEvent, source: &AnyObject) -> *mut AnyObject {
      if self.ivars().drive.get().is_some_and(|drive| drive.presses.get()) {
        self.drags_nothing();
        return null_mut();
      }
      unsafe { msg_send![super(self), beginDraggingSessionWithItems: items, event: event, source: source] }
    }

    #[unsafe(method(willOpenMenu:withEvent:))]
    fn will_open_menu(&self, menu: &NSMenu, event: &NSEvent) {
      let (): () = unsafe { msg_send![super(self), willOpenMenu: menu, withEvent: event] };
      // It would hold the whole app until the person closes it.
      if self.ivars().drive.get().is_some_and(|drive| drive.presses.get()) {
        menu.removeAllItems();
        menu.cancelTrackingWithoutAnimation();
        return;
      }
      for item in menu.itemArray().iter() {
        let Some(id) = item.identifier() else {
          continue;
        };
        let id = id.to_string();
        if NOT_IN_MENU.contains(&id.as_str()) {
          menu.removeItem(&item);
        } else if id == "WKMenuItemIdentifierOpenLinkInNewWindow" {
          item.setTitle(ns_string!("Open Link in New Tab"));
        } else if id == "WKMenuItemIdentifierOpenImageInNewWindow" {
          item.setTitle(ns_string!("Open Image in New Tab"));
        } else if id == "WKMenuItemIdentifierOpenMediaInNewWindow" {
          item.setTitle(ns_string!("Open Video in New Tab"));
        }
      }
    }
  }
);

impl View {
  pub(super) fn away(&self) -> &Away {
    &self.ivars().away
  }

  fn undoes(&self) -> Retained<NSUndoManager> {
    let undo = &self.ivars().undo;
    undo.get_or_init(|| NSUndoManager::new(self.mtm())).clone()
  }

  /// WebKit is told that the drag ended where it began, and what it had put on the pasteboard for it goes.
  fn drags_nothing(&self) {
    // SAFETY: AppKit's own name for it.
    let pasteboard = unsafe { NSPasteboard::pasteboardWithName(NSPasteboardNameDrag) };
    pasteboard.clearContents();
    let view = objc2::rc::Weak::new(self);
    let _ = once(0.0, move || {
      let ends = sel!(draggingSession:endedAtPoint:operation:);
      if let Some(view) = view.load()
        && view.respondsToSelector(ends)
      {
        let (nobody, at) = (null_mut::<AnyObject>(), NSPoint::new(0.0, 0.0));
        // SAFETY: WebKit has it as what it drags from. It does not look at the session.
        let (): () = unsafe { msg_send![&view, draggingSession: nobody, endedAtPoint: at, operation: 0_usize] };
      }
    });
  }

  /// A press of an agent's is one of the person's for the page, but shows no menu.
  pub(super) fn agent_presses(&self, presses: impl FnOnce()) {
    presses();
    if let Some(drive) = self.ivars().drive.get() {
      drive.presses.set(true);
    }
  }

  fn shifts(&self, event: &NSEvent) {
    if let Some(drive) = self.ivars().drive.get() {
      drive.shifts(event);
    }
  }

  fn person_presses(&self) {
    self.ivars().is_pressed();
    if let Some(drive) = self.ivars().drive.get() {
      drive.presses.set(false);
    }
  }

  pub(super) fn edits(&self, edit: Edit) {
    let none = None::<&AnyObject>;
    let undo = self.undoes();
    // SAFETY: a web view has these of AppKit's commands, which take a sender or none.
    unsafe {
      match edit {
        Edit::Copy => msg_send![self, copy: none],
        Edit::Cut => msg_send![self, cut: none],
        Edit::Paste => msg_send![self, paste: none],
        Edit::SelectAll => msg_send![self, selectAll: none],
        Edit::Undo if undo.canUndo() => undo.undo(),
        Edit::Redo if undo.canRedo() => undo.redo(),
        Edit::Undo | Edit::Redo => {}
      }
    }
  }

  fn gives(&self, event: &NSEvent) {
    let old = self.ivars().given.replace(Some(event.into()));
    drop(old);
  }

  fn came_back(&self, event: &NSEvent) -> bool {
    let given = self.ivars().given.borrow();
    given.as_deref().is_some_and(|given| std::ptr::eq(given, event))
  }

  /// The view below all others in the window has Rune's keys, and Rune hears one before this
  /// returns. True when the app did something with it.
  fn offers(&self, event: &NSEvent) -> bool {
    let Some(below) = self.window().and_then(|window| window.contentView()) else {
      return false;
    };
    let state = self.ivars();
    state.left.set(false);
    state.offers.set(true);
    let (): () = unsafe { msg_send![&*below, keyDown: event] };
    state.offers.set(false);
    !state.left.take()
  }
}

define_class!(
  #[unsafe(super(NSObject))]
  #[thread_kind = MainThreadOnly]
  #[name = "TaliaTabDelegate"]
  #[ivars = Rc<State>]
  struct Delegate;

  unsafe impl NSObjectProtocol for Delegate {}

  impl Delegate {
    #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
    fn observes(
      &self,
      _key: Option<&NSString>,
      _of: Option<&AnyObject>,
      _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>,
      _context: *mut c_void,
    ) {
      self.ivars().moves();
    }

    /// Not in WebKit's public headers. Where it is not asked for, a page is left without a word.
    #[unsafe(method(_webView:runBeforeUnloadConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
    fn before_unload(
      &self,
      _view: &WKWebView,
      message: &NSString,
      _frame: &WKFrameInfo,
      done: &DynBlock<dyn Fn(Bool)>,
    ) {
      self.ivars().asks(Question::Confirm(done.copy()), "beforeunload", message, None);
    }
  }

  unsafe impl WKNavigationDelegate for Delegate {
    #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
    fn may_go(
      &self,
      view: &WKWebView,
      action: &WKNavigationAction,
      done: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
    ) {
      let state = self.ivars();
      let to = address(unsafe { action.request() }.URL());
      if !may_go(&to) {
        return done.call((WKNavigationActionPolicy::Cancel,));
      }
      let is_download = unsafe { action.shouldPerformDownload() };
      if !is_download && is_web(&to) && beside(action) {
        // The wheel's button, or ⌘ with the click.
        if to.len() <= LONGEST_ADDRESS && state.takes_press() && state.may_open() {
          state.say(Said::Opens(state.shown(&to), state.is_agents()));
        }
        return done.call((WKNavigationActionPolicy::Cancel,));
      }
      // Without one it is on its way to a window, which asks again.
      let frame = unsafe { action.targetFrame() };
      let is_main = frame.as_ref().is_some_and(|frame| unsafe { frame.isMainFrame() });
      let is_window = frame.is_none() && !is_download;
      match state.leads(&to) {
        _ if is_window => {}
        Lead::Elsewhere if is_main && !is_download => {
          if let Some(far) = state.far() {
            far.forgets(state);
          }
        }
        Lead::Elsewhere => {}
        Lead::There if state.far().is_some_and(|far| far.is_open()) => {
          // A frame of a page that is from there too. No rule asks for a frame's address yet.
          if !is_main && !state.is_there.get() {
            return done.call((WKNavigationActionPolicy::Cancel,));
          }
        }
        Lead::There if is_main && !is_download => {
          if let (Some(far), Some(view)) = (state.far(), view.downcast_ref::<View>()) {
            let decision = Decision::new(done.copy());
            far.holds(state, view.retain(), decision, to, &state.store.data);
            return;
          }
        }
        Lead::Under(there) => {
          done.call((WKNavigationActionPolicy::Cancel,));
          if is_main {
            // With what a form sends.
            let request = unsafe { action.request() }.mutableCopy();
            if let Some(url) = NSURL::URLWithString(&NSString::from_str(&there)) {
              request.setURL(Some(&url));
              let _ = unsafe { view.loadRequest(&request) };
            }
          }
          return;
        }
        Lead::There | Lead::Nowhere => {
          done.call((WKNavigationActionPolicy::Cancel,));
          if is_main {
            state.goes_not(&to);
          }
          return;
        }
      }
      done.call((if is_download { WKNavigationActionPolicy::Download } else { GOES_ON },));
    }

    #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
    fn may_show(
      &self,
      _view: &WKWebView,
      response: &WKNavigationResponse,
      done: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
    ) {
      let shows = unsafe { response.canShowMIMEType() };
      let answer = unsafe { response.response() };
      if let Some(drive) = self.ivars().drive.get()
        && unsafe { response.isForMainFrame() }
      {
        let status = answer.downcast_ref::<NSHTTPURLResponse>().map(|answer| answer.statusCode());
        drive.status.set(status.and_then(|status| u16::try_from(status).ok()));
      }
      let policy = if shows && !is_attachment(&answer) {
        WKNavigationResponsePolicy::Allow
      } else {
        let state = self.ivars();
        if state.drive.get().is_some() && unsafe { response.isForMainFrame() } {
          state.say(Said::Fetches(state.begun.get()));
        }
        WKNavigationResponsePolicy::Download
      };
      done.call((policy,));
    }

    #[unsafe(method(webView:navigationAction:didBecomeDownload:))]
    fn action_downloads(&self, _view: &WKWebView, _action: &WKNavigationAction, download: &WKDownload) {
      self.ivars().downloads_it(&download.into(), self.mtm());
    }

    #[unsafe(method(webView:navigationResponse:didBecomeDownload:))]
    fn response_downloads(
      &self,
      _view: &WKWebView,
      _response: &WKNavigationResponse,
      download: &WKDownload,
    ) {
      self.ivars().downloads_it(&download.into(), self.mtm());
    }

    #[unsafe(method(webView:didStartProvisionalNavigation:))]
    fn begins(&self, view: &WKWebView, _navigation: Option<&WKNavigation>) {
      let state = self.ivars();
      // WebKit does not say that what a server asked for the page before is over.
      state.signs_in(None);
      state.begun.set(state.begun.get().wrapping_add(1));
      if let Some(drive) = state.drive.get() {
        drive.status.set(None);
        state.say(Said::Begun {
          begun: state.begun.get(),
          url: state.shown(&address(unsafe { view.URL() })),
        });
      }
      state.moves();
    }

    #[unsafe(method(webView:didCommitNavigation:))]
    fn commits(&self, view: &WKWebView, _navigation: Option<&WKNavigation>) {
      let state = self.ivars();
      let at = address(unsafe { view.URL() });
      state.is_there.set(state.far().is_some_and(|far| far.shown(&at).is_some()));
      // The page that wanted files is gone, and one that was left may have asked for a name since.
      self.ivars().gives(&[]);
      self.ivars().signs_in(None);
      if let Some(drive) = state.drive.get() {
        // Of this page nothing is said yet.
        drive.opens.set(Opens::Unsaid);
        state.say(Said::Came {
          begun: state.begun.get(),
          url: state.shown(&at),
          status: drive.status.take(),
          back: unsafe { view.canGoBack() },
          forward: unsafe { view.canGoForward() },
        });
      }
      self.ivars().moves();
    }

    #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
    fn fails_early(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>, error: &NSError) {
      self.ivars().failed(error);
    }

    #[unsafe(method(webView:didFailNavigation:withError:))]
    fn fails(&self, _view: &WKWebView, _navigation: Option<&WKNavigation>, error: &NSError) {
      self.ivars().failed(error);
    }

    #[unsafe(method(webViewWebContentProcessDidTerminate:))]
    fn crashes(&self, _view: &WKWebView) {
      self.ivars().crashed();
    }

    #[unsafe(method(webView:didReceiveAuthenticationChallenge:completionHandler:))]
    fn signs_in(
      &self,
      _view: &WKWebView,
      challenge: &NSURLAuthenticationChallenge,
      done: &DynBlock<dyn Fn(NSURLSessionAuthChallengeDisposition, *mut NSURLCredential)>,
    ) {
      let state = self.ivars();
      let space = challenge.protectionSpace();
      let method = space.authenticationMethod();
      let by_name = unsafe {
        [
          NSURLAuthenticationMethodDefault,
          NSURLAuthenticationMethodHTTPBasic,
          NSURLAuthenticationMethodHTTPDigest,
          NSURLAuthenticationMethodNTLM,
        ]
      };
      if space.isProxy() || !by_name.iter().any(|one| **one == *method) {
        // A certificate is looked at as everywhere on this computer.
        done.call((
          NSURLSessionAuthChallengeDisposition::PerformDefaultHandling,
          null_mut(),
        ));
        return;
      }
      if state.ended.get() || state.sign_in.borrow().is_some() {
        done.call((NSURLSessionAuthChallengeDisposition::UseCredential, null_mut()));
        return;
      }
      state.sign_in.replace(Some(done.copy()));
      let host = cut(&space.host().to_string(), LONGEST_TITLE);
      let shown = state.shown(&format!("http://{host}/"));
      let host = shown.strip_prefix("http://").map_or(&*host, |shown| shown.trim_end_matches('/'));
      state.say(Said::SignIn {
        host: format!("{host}:{}", space.port()),
        realm: text(space.realm(), LONGEST_TITLE),
        again: challenge.previousFailureCount() > 0,
      });
    }
  }

  unsafe impl WKUIDelegate for Delegate {
    #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
    fn opens(
      &self,
      _view: &WKWebView,
      configuration: &WKWebViewConfiguration,
      action: &WKNavigationAction,
      features: &WKWindowFeatures,
    ) -> Option<Retained<WKWebView>> {
      let state = self.ivars();
      let is_tab = state.drive.get().is_none_or(|drive| is_tabs(drive, action));
      popup(state, self.mtm(), configuration, action, !is_tab || is_window(features))
    }

    #[unsafe(method(webViewDidClose:))]
    fn closes(&self, _view: &WKWebView) {
      self.ivars().say(Said::Closed);
    }

    #[unsafe(method(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:))]
    fn alerts(
      &self,
      _view: &WKWebView,
      message: &NSString,
      _frame: &WKFrameInfo,
      done: &DynBlock<dyn Fn()>,
    ) {
      self.ivars().asks(Question::Alert(done.copy()), "alert", message, None);
    }

    #[unsafe(method(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:))]
    fn confirms(
      &self,
      _view: &WKWebView,
      message: &NSString,
      _frame: &WKFrameInfo,
      done: &DynBlock<dyn Fn(Bool)>,
    ) {
      self.ivars().asks(Question::Confirm(done.copy()), "confirm", message, None);
    }

    #[unsafe(method(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:))]
    fn prompts(
      &self,
      _view: &WKWebView,
      message: &NSString,
      default: Option<&NSString>,
      _frame: &WKFrameInfo,
      done: &DynBlock<dyn Fn(*mut NSString)>,
    ) {
      self.ivars().asks(Question::Prompt(done.copy()), "prompt", message, default);
    }

    #[unsafe(method(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:))]
    fn chooses(
      &self,
      _view: &WKWebView,
      parameters: &WKOpenPanelParameters,
      _frame: &WKFrameInfo,
      done: &DynBlock<dyn Fn(*mut NSArray<NSURL>)>,
    ) {
      let state = self.ivars();
      state.gives(&[]);
      if state.ended.get() || state.is_unasked() {
        return done.call((null_mut(),));
      }
      state.chooser.replace(Some(done.copy()));
      state.say(Said::Files(unsafe { parameters.allowsMultipleSelection() }));
    }

    #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
    fn records(
      &self,
      _view: &WKWebView,
      _origin: &WKSecurityOrigin,
      _frame: &WKFrameInfo,
      _kind: WKMediaCaptureType,
      done: &DynBlock<dyn Fn(WKPermissionDecision)>,
    ) {
      done.call((WKPermissionDecision::Deny,));
    }
  }
);

/// Whether nothing but a tab can be meant: a link or a form asks for no more, and what a script asked for
/// its own script knows. Whatever is not known to be a tab is a window, which no agent has.
fn is_tabs(drive: &Drive, action: &WKNavigationAction) -> bool {
  let said = drive.opens();
  let kind = unsafe { action.navigationType() };
  let is_plain = kind == WKNavigationType::LinkActivated || kind == WKNavigationType::FormSubmitted;
  let is_shifted = unsafe { action.modifierFlags() }.contains(NSEventModifierFlags::Shift);
  !is_shifted && said != Opens::Window && (said == Opens::Tab || is_plain)
}

/// Whether the page asked for more than a tab, by what WebKit tells. It does not tell of `popup`, nor of
/// what the page wants to have.
fn is_window(features: &WKWindowFeatures) -> bool {
  // SAFETY: only read, on the main thread.
  unsafe {
    let place = [features.x(), features.y(), features.width(), features.height()];
    let has = [
      features.toolbarsVisibility(),
      features.menuBarVisibility(),
      features.statusBarVisibility(),
      features.allowsResizing(),
    ];
    place.iter().any(Option::is_some) || has.iter().flatten().any(|has| !has.as_bool())
  }
}

fn popup(
  state: &State,
  mtm: MainThreadMarker,
  configuration: &WKWebViewConfiguration,
  action: &WKNavigationAction,
  is_window: bool,
) -> Option<Retained<WKWebView>> {
  let to = address(unsafe { action.request() }.URL());
  // WebKit asks only after a press, since scripts may not open windows by themselves.
  if state.ended.get() || state.is_unasked() || !(to.is_empty() || may_go(&to)) || !state.may_open() {
    return None;
  }
  let new = New::one_more()?;
  let drive = state.drive.get();
  if drive.is_some() {
    // Else its scripts and its rules would be those of the page that opens it, and end with that.
    // SAFETY: a new one, on the main thread, before there is a view with it.
    unsafe { configuration.setUserContentController(&WKUserContentController::new(mtm)) };
  }
  let tab = Tab::with(
    mtm,
    State::new(&state.store, &state.downloads, &state.wakes, Rc::clone(&state.looked)),
    configuration,
  );
  if let Some(drive) = drive {
    // Nothing loads without them.
    if tab.state.far().is_some_and(|far| !far.rules_hold(&tab.view)) {
      return None;
    }
    // The controller is a new one.
    hears_pinches(&tab.view);
    let own = Drive::new(drive.scripts());
    own.listens(&tab.state, &tab.view);
    let _ = tab.state.drive.set(own);
  }
  tab.state.new.set(Some(new));
  let view = tab.view.clone();
  state.say(Said::Popup {
    tab,
    is_window,
    by_agent: state.is_agents(),
  });
  Some(Retained::into_super(view))
}

/// Has the pages of a view hear of a pinch as in Chromium. Once for each controller of scripts: a page's new
/// tab has that of the one it came from.
fn hears_pinches(view: &View) {
  let mtm = view.mtm();
  // SAFETY: on the main thread, before anything loads in it.
  unsafe {
    let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
      mtm.alloc(),
      &NSString::from_str(include_str!("pinch.js")),
      WKUserScriptInjectionTime::AtDocumentStart,
      false,
      &WKContentWorld::worldWithName(ns_string!("talia-pinch"), mtm),
    );
    view.configuration().userContentController().addUserScript(&script);
  }
}

/// Sends a view there.
pub(super) fn loads(view: &WKWebView, address: &str) {
  if let Some(url) = NSURL::URLWithString(&NSString::from_str(address)) {
    let _ = unsafe { view.loadRequest(&NSURLRequest::requestWithURL(&url)) };
  }
}

/// Whether the person wants the link in a tab of its own.
fn beside(action: &WKNavigationAction) -> bool {
  let is_link = unsafe { action.navigationType() } == WKNavigationType::LinkActivated;
  // The left button is 1 here, the wheel's 4.
  let button: NSInteger = unsafe { action.buttonNumber() };
  let flags = unsafe { action.modifierFlags() };
  // Without a frame it is on its way to a window, which comes as one ("createWebView…").
  is_link
    && unsafe { action.targetFrame() }.is_some()
    && (button > 1 || flags.contains(NSEventModifierFlags::Command))
}

fn is_attachment(response: &NSURLResponse) -> bool {
  let Some(response) = response.downcast_ref::<NSHTTPURLResponse>() else {
    return false;
  };
  let kind = response.valueForHTTPHeaderField(ns_string!("Content-Disposition"));
  kind.is_some_and(|kind| begins(kind.to_string().trim_start(), "attachment"))
}

/// A tab that runs. Dropping it closes it.
pub struct Tab {
  state: Rc<State>,
  view: Retained<View>,
  delegate: Retained<Delegate>,
  mark: RefCell<Option<Retained<super::mark::Shown>>>,
}

impl std::fmt::Debug for Tab {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("Tab").finish_non_exhaustive()
  }
}

impl Tab {
  /// Opens one at `address`. `wakes` is called when there is news to ask for. None off the main
  /// thread.
  #[must_use]
  pub fn open(
    address: &str,
    store: &Rc<Store>,
    downloads: &Rc<Downloads>,
    wakes: &Rc<dyn Fn()>,
    scripts: Option<Scripts>,
  ) -> Option<Self> {
    let mtm = MainThreadMarker::new()?;
    let configuration = unsafe { WKWebViewConfiguration::new(mtm) };
    unsafe {
      configuration.setWebsiteDataStore(&store.data);
      configuration.setApplicationNameForUserAgent(Some(&NSString::from_str(NAME)));
      configuration.setMediaTypesRequiringUserActionForPlayback(WKAudiovisualMediaTypes::All);
      let preferences = configuration.preferences();
      preferences.setJavaScriptCanOpenWindowsAutomatically(false);
    }
    let tab = Self::with(mtm, State::new(store, downloads, wakes, Rc::default()), &configuration);
    hears_pinches(&tab.view);
    if let Some(scripts) = scripts {
      let drive = Drive::new(scripts);
      drive.listens(&tab.state, &tab.view);
      let _ = tab.state.drive.set(drive);
    }
    if let Some(far) = tab.state.far() {
      tab.state.keeps_rules.set(true);
      let state = Rc::downgrade(&tab.state);
      let view = objc2::rc::Weak::from_retained(&tab.view);
      far.keeps(&tab.view, move || {
        if let (Some(state), Some(view)) = (state.upgrade(), view.load()) {
          let to = state.waits_for.take();
          if state.far().is_some_and(|far| far.has_no_rules()) {
            // Who asks for a place later hears it from `go`.
            return to.into_iter().for_each(|to| state.goes_not(&to));
          }
          state.keeps_rules.set(false);
          if let Some(to) = to {
            loads(&view, &to);
          }
        }
      });
    }
    tab.go(address);
    Some(tab)
  }

  fn with(mtm: MainThreadMarker, state: Rc<State>, configuration: &WKWebViewConfiguration) -> Self {
    let view = mtm.alloc::<View>().set_ivars(Rc::clone(&state));
    // Until it is in the window.
    let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(800.0, 600.0));
    let view: Retained<View> =
      unsafe { msg_send![super(view), initWithFrame: frame, configuration: configuration] };
    let delegate = mtm.alloc::<Delegate>().set_ivars(Rc::clone(&state));
    let delegate: Retained<Delegate> = unsafe { msg_send![super(delegate), init] };
    unsafe {
      view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*delegate)));
      view.setUIDelegate(Some(ProtocolObject::from_ref(&*delegate)));
      view.setAllowsBackForwardNavigationGestures(true);
      view.setAllowsMagnification(true);
      for key in PLACE {
        view.addObserver_forKeyPath_options_context(
          &delegate,
          &NSString::from_str(key),
          NSKeyValueObservingOptions::empty(),
          null_mut(),
        );
      }
    }
    view.setAutoresizingMask(
      NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
    );
    if let Some(far) = state.far() {
      far.comes(&state, &view);
    }
    Self {
      state,
      view,
      delegate,
      mark: RefCell::default(),
    }
  }

  /// Puts it into a view, which it fills. False when that is none of AppKit's.
  pub fn put_into(&self, place: &impl HasWindowHandle) -> bool {
    let Ok(handle) = place.window_handle() else {
      return false;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
      return false;
    };
    // SAFETY: the handle is of a view that is there as long as `place` is borrowed.
    let place: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    self.view.setFrame(place.bounds());
    place.addSubview(&self.view);
    // The app gave it the keyboard before it was here.
    if self.state.has_keys.get()
      && let Some(window) = place.window()
    {
      window.makeFirstResponder(Some(&self.view));
    }
    true
  }

  pub fn go(&self, address: &str) {
    self.state.answers(false, "");
    let whole = url::Url::parse(address).ok().map(String::from);
    match whole.filter(|whole| may_go(whole)) {
      Some(whole) => {
        let to = match self.state.leads(&whole) {
          Lead::Nowhere => return self.state.goes_not(&whole),
          Lead::Under(there) => there,
          Lead::Elsewhere | Lead::There => whole,
        };
        if self.state.keeps_rules.get() && self.state.far().is_some_and(|far| far.has_no_rules()) {
          self.state.goes_not(&to);
        } else if self.state.keeps_rules.get() {
          self.state.waits_for.replace(Some(to));
        } else {
          loads(&self.view, &to);
        }
      }
      None => {
        self.state.begun.set(self.state.begun.get().wrapping_add(1));
        self.state.say(Said::Failed {
          begun: self.state.begun.get(),
          url: cut(address, LONGEST_ADDRESS),
          kind: "NSURLErrorDomain".to_owned(),
          code: -1000,
          words: "The address is not valid.".to_owned(),
        });
      }
    }
  }

  pub fn back(&self) {
    self.state.answers(false, "");
    let _ = unsafe { self.view.goBack() };
  }

  pub fn forward(&self) {
    self.state.answers(false, "");
    let _ = unsafe { self.view.goForward() };
  }

  pub fn stop(&self) {
    self.state.signs_in(None);
    self.state.waits_for.take();
    if let Some(far) = self.state.far() {
      far.forgets(&self.state);
      // Nothing may load yet that says so.
      self.state.moves();
    }
    unsafe { self.view.stopLoading() };
  }

  /// `anew`: without what the cache has.
  pub fn reload(&self, anew: bool) {
    self.state.answers(false, "");
    let _ = if anew {
      unsafe { self.view.reloadFromOrigin() }
    } else {
      unsafe { self.view.reload() }
    };
  }

  pub fn zoom(&self, factor: f64) {
    unsafe { self.view.setPageZoom(factor.clamp(0.05, 10.0)) };
  }

  /// The colours that pages are asked to use; none are the system's.
  pub fn dark(&self, is_dark: Option<bool>) {
    let look = is_dark.and_then(|is_dark| {
      NSAppearance::appearanceNamed(unsafe {
        if is_dark {
          NSAppearanceNameDarkAqua
        } else {
          NSAppearanceNameAqua
        }
      })
    });
    self.view.setAppearance(look.as_deref());
  }

  /// A page that nobody sees draws nothing.
  pub fn seen(&self, is: bool) {
    self.view.setHidden(!is);
  }

  pub fn answers(&self, accepts: bool, words: &str) {
    self.state.answers(accepts, words);
  }

  pub fn signs_in(&self, with: Option<(&str, &str)>) {
    self.state.signs_in(with);
  }

  /// The answer to [`Said::Words`] of this number.
  pub fn replies(&self, question: u64, words: &str) {
    if let Some(drive) = self.state.drive.get() {
      drive.replies(question, words);
    }
  }

  /// The body of an asynchronous function of the page's own world, which returns a text. It is told by
  /// [`Said::Ran`] with this number.
  pub fn runs(&self, number: u64, body: &str) {
    if let Some(drive) = self.state.drive.get() {
      // Such a one may do what a press may.
      self.state.hand.set(Some(Instant::now()));
      drive.runs(&self.state, number, body);
    }
  }

  /// See [`Said::Pictured`].
  pub fn pictures(&self, number: u64) {
    if let Some(drive) = self.state.drive.get() {
      drive.pictures(&self.state, number);
    }
  }

  /// What the page shows, of at most so many pixels: see [`Said::Frame`].
  pub fn frame(&self, most: u32) {
    super::frame::takes(&self.view, &self.state, Some(most));
  }

  /// All of it: see [`Said::Shot`].
  pub fn shot(&self) {
    super::frame::takes(&self.view, &self.state, None);
  }

  /// Runs a script of the app's in the page: the body of an asynchronous function that returns a text, in
  /// a world where the page's own do not reach, or among them. It is no press of anybody's.
  /// [`Said::Looked`] has this number then.
  pub fn looks(&self, number: u64, is_apart: bool, body: &str) {
    self.state.looked.set(Some(Instant::now()));
    let state = Rc::downgrade(&self.state);
    let done = RcBlock::new(move |value: *mut AnyObject, _: *mut NSError| {
      let Some(state) = state.upgrade() else { return };
      // SAFETY: WebKit gives a value that is there while the block runs, or none.
      let words = unsafe { value.as_ref() }.and_then(|value| value.downcast_ref::<NSString>());
      let words = words.filter(|words| is_apart || words.length() <= LONGEST_ANSWER);
      let came = words.map(ToString::to_string);
      state.say(Said::Looked(number, came.ok_or_else(|| "The page did not answer".to_owned())));
    });
    let mtm = self.view.mtm();
    // SAFETY: on the main thread, and without arguments.
    unsafe {
      // Two fingers of the person's made the page larger, and it would be marked beside what is meant.
      if is_apart && (self.view.magnification() - 1.0).abs() > 1e-6 {
        self.view.setMagnification(1.0);
      }
      let world = if is_apart {
        let named = || WKContentWorld::worldWithName(ns_string!("talia-marks"), mtm);
        self.state.world.get_or_init(named).clone()
      } else {
        WKContentWorld::pageWorld(mtm)
      };
      self.view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
        &NSString::from_str(body),
        None,
        None,
        &world,
        Some(&done),
      );
    }
  }

  /// Shows where an agent's pointer is, or takes it away. No picture of the page has it.
  pub fn marks(&self, mark: Option<Mark>) {
    super::mark::Shown::on(&self.view, &mut self.mark.borrow_mut(), mark);
  }

  pub fn points(&self, at: &Point) {
    if let Some(drive) = self.state.drive.get()
      && !self.state.holds()
    {
      drive.points(at);
    }
  }

  pub fn strikes(&self, stroke: &Stroke) {
    if let Some(drive) = self.state.drive.get()
      && !self.state.holds()
    {
      drive.strikes(stroke);
    }
  }

  /// Ends the page's process. It says [`Said::Crashed`] then.
  pub fn kills(&self) {
    if let Some(drive) = self.state.drive.get() {
      drive.kill(&self.state);
    }
  }

  /// Whether the page goes on as one that is looked at while something hides its window.
  pub fn is_kept(&self, is: bool) {
    super::drive::is_kept(&self.view, is, self.state.drive.get().is_some());
  }

  /// Into a window of its own that nobody sees, this large: to be worked in there. [`Tab::put_into`]
  /// takes it back.
  pub fn goes_away(&self, width: f64, height: f64) {
    self.state.away.goes(&self.view, (width, height));
  }

  /// Nobody works in it where nobody sees it any more.
  pub fn comes_back(&self) {
    self.state.away.comes_back();
  }

  /// How large it is drawn, once it was.
  pub fn size(&self) -> Option<(f64, f64)> {
    let size = self.view.bounds().size;
    (size.width >= 1.0 && size.height >= 1.0).then_some((size.width, size.height))
  }

  /// Where the person's pointer is on the page, from its corner, and whether a button is down. None
  /// where something else lies there.
  pub fn pointer(&self) -> Option<((f64, f64), bool)> {
    let window = self.view.window()?;
    let at = NSEvent::mouseLocation();
    // Also one of another app's.
    let front = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(at, 0, self.view.mtm());
    if front != window.windowNumber() {
      return None;
    }
    let inside = window.mouseLocationOutsideOfEventStream();
    let hit = window.contentView()?.hitTest(inside)?;
    if !hit.isDescendantOf(&self.view) {
      return None;
    }
    let at = self.view.convertPoint_fromView(inside, None);
    Some(((at.x, at.y), NSEvent::pressedMouseButtons() != 0))
  }

  /// None cancels the page's picker.
  pub fn gives(&self, files: &[PathBuf]) {
    self.state.gives(files);
  }

  /// Looks for the words from the top on; none end it.
  pub fn find(&self, words: &str) {
    // The place that was found is the page's selection, and a search goes on from there. In a world
    // of its own a script meets nothing of the page's.
    let world = unsafe { WKContentWorld::defaultClientWorld(self.view.mtm()) };
    unsafe {
      self
        .view
        .evaluateJavaScript_inFrame_inContentWorld_completionHandler(
          ns_string!("getSelection().removeAllRanges()"),
          None,
          &world,
          None,
        );
    }
    if !words.is_empty() {
      self.find_on(words, true);
    }
  }

  pub fn find_on(&self, words: &str, on: bool) {
    let state = Rc::clone(&self.state);
    let found = RcBlock::new(move |result: NonNull<WKFindResult>| {
      // SAFETY: WebKit gives a result that is there while the block runs.
      state.say(Said::Found(unsafe { result.as_ref().matchFound() }));
    });
    unsafe {
      let how = WKFindConfiguration::new(self.view.mtm());
      how.setBackwards(!on);
      self.view.findString_withConfiguration_completionHandler(
        &NSString::from_str(words),
        Some(&how),
        &found,
      );
    }
  }

  /// Whether the app's element that the page is in has the keyboard.
  pub fn has_keys(&self, has: bool) {
    self.state.has_keys.set(has);
  }

  /// The app was asked for a key and leaves it to the page. False when it was not asked: the page
  /// has had it, or has the keyboard no more.
  pub fn leaves(&self) -> bool {
    let is_asked = self.state.offers.get();
    if is_asked {
      self.state.left.set(true);
    }
    is_asked
  }

  /// What it said since, in its order.
  #[must_use]
  pub fn news(&self) -> Vec<Said> {
    let mut news = self.state.said.take();
    for one in &news {
      if let Said::Popup { tab, .. } = one {
        // It is known now.
        drop(tab.state.new.take());
        tab.state.moves();
      }
    }
    // Where it is comes last: it is newer than all else that was said.
    if self.state.moved.replace(false) {
      let view = &self.view;
      news.push(Said::At {
        begun: self.state.begun.get(),
        url: self.state.shown(&address(unsafe { view.URL() })),
        title: text(unsafe { view.title() }, LONGEST_TITLE),
        loading: unsafe { view.isLoading() },
        back: unsafe { view.canGoBack() },
        forward: unsafe { view.canGoForward() },
      });
    }
    news
  }
}

impl Drop for Tab {
  fn drop(&mut self) {
    let state = &self.state;
    state.ended.set(true);
    // WebKit ends the program when one of its blocks is never called.
    state.answers(false, "");
    state.signs_in(None);
    state.gives(&[]);
    if let Some(far) = state.far() {
      far.leaves(state, &state.store.data);
    }
    let running = state.running.take();
    for one in &running {
      if let Some(timer) = one._delegate.ivars().measures.get() {
        timer.invalidate();
      }
      unsafe {
        one.download.setDelegate(None);
        one.download.cancel(None);
      }
    }
    unsafe {
      for key in PLACE {
        self
          .view
          .removeObserver_forKeyPath(&self.delegate, &NSString::from_str(key));
      }
      self.view.setNavigationDelegate(None);
      self.view.setUIDelegate(None);
      self.view.stopLoading();
    }
    self.view.removeFromSuperview();
    if let Some(drive) = state.drive.get() {
      let content = unsafe { self.view.configuration().userContentController() };
      drive.ends(&content);
    }
    state.away.ends();
    // Tabs and files that nobody has heard of go too.
    let said = state.said.take();
    drop(said);
    drop(running);
  }
}
