//! talia: the way of a store's tabs to `localhost` of another computer (`tab.rs`).
//!
//! WebKit never asks a proxy for `localhost` itself, and does for the names below it. So a page of
//! that computer has such a name here ([`Names`]), and all that has one goes through a proxy that the
//! app gives while a tab needs it: a door. Before, and after, it leads to a port of this app that hangs
//! up at once ([`nowhere`]). Rules keep out what is not to go there: `localhost` of this computer for every page, and
//! the other's for all pages but its own. Nothing of this touches other sites.
//!
//! As in `tab.rs`: no block of WebKit's is called while one of the cells here is borrowed.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_void};
use std::net::{Ipv4Addr, TcpListener};
use std::ptr::{NonNull, null_mut};
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::runtime::NSObjectProtocol;
use objc2::{ClassType, MainThreadMarker, available, msg_send, sel};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString, NSTimer, ns_string};
use objc2_web_kit::{
  WKContentRuleList, WKContentRuleListStore, WKNavigationActionPolicy, WKPreferences, WKWebView,
  WKWebsiteDataStore,
};

use super::tab::{Said, State, View, timer};

/// Seconds between two looks at whether the door is used, and for how long it stays after that.
const LOOK: f64 = 2.0;
const LINGER: Duration = Duration::from_secs(10);
/// The first WebKit whose rules were seen to hold for service workers too, as its framework counts.
const RULES_HOLD_FOR_WORKERS: u32 = 624;

/// The port that leads nowhere: ours for as long as the app runs, and whoever comes is hung up on. One
/// that is only free would not do, since any program can listen there, also below 1024, and would get
/// what a page still asks for after its door is gone.
fn nowhere() -> String {
  static PORT: OnceLock<u16> = OnceLock::new();
  let opens = || {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let hangs_up = move || {
      for came in listener.incoming() {
        if came.is_err() {
          // Out of files, for one: not in a busy circle.
          std::thread::sleep(Duration::from_millis(100));
        }
      }
    };
    let thread = std::thread::Builder::new().name("nowhere".to_owned());
    thread.spawn(hangs_up).ok()?;
    Some(port)
  };
  let port = PORT.get().copied().or_else(|| {
    let port = opens()?;
    Some(*PORT.get_or_init(|| port))
  });
  // Nobody can listen on the port 0, nor connect to it.
  port.unwrap_or_default().to_string()
}

/// What the app knows of addresses of that computer.
pub trait Names {
  fn leads(&self, address: &str) -> Lead;
  /// Whether a download that began at `first` may go on from `from` to `to`, where it is led.
  fn follows(&self, first: &str, from: &str, to: &str) -> bool;
  /// What an address that the engine has stands for, where that is another one.
  fn shown(&self, address: &str) -> Option<String>;
}

/// WebKit's "content rules", which keep pages from what is not theirs: the local network, and `localhost`
/// when it is another computer's. Without them no page is loaded.
#[derive(Clone, Debug)]
pub struct Rules {
  /// While `localhost` is this computer's.
  pub here: String,
  pub elsewhere: String,
}

/// Where an address leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lead {
  /// To a site that is no matter of this.
  Elsewhere,
  /// To that computer, under this other address.
  Under(String),
  /// There, and it is such another address.
  There,
  /// There, and nothing can lead to it from here.
  Nowhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
  Shut,
  Open,
  /// The app has lost the door while a page counts on it, and may give another one.
  Lost,
}

/// A question of WebKit's whether a page may go on, which must be answered.
pub(super) struct Decision(Cell<Option<RcBlock<dyn Fn(WKNavigationActionPolicy)>>>);

impl Decision {
  pub(super) fn new(done: RcBlock<dyn Fn(WKNavigationActionPolicy)>) -> Self {
    Self(Cell::new(Some(done)))
  }

  fn is(&self, policy: WKNavigationActionPolicy) {
    if let Some(done) = self.0.take() {
      done.call((policy,));
    }
  }
}

impl Drop for Decision {
  fn drop(&mut self) {
    self.is(WKNavigationActionPolicy::Cancel);
  }
}

/// A page that waits for the door.
struct Held {
  tab: Weak<State>,
  view: Retained<View>,
  decision: Decision,
  /// As the engine has it.
  address: String,
}

struct There {
  state: Weak<State>,
  view: objc2::rc::Weak<View>,
}

pub(super) struct Far {
  names: Box<dyn Names>,
  rules: Rules,
  /// The server is on this computer: there is no other one.
  is_here: Cell<bool>,
  way: Cell<Way>,
  wish: Cell<u64>,
  /// It is not answered yet.
  wishes: Cell<bool>,
  held: RefCell<Vec<Held>>,
  used: Cell<Instant>,
  looks: RefCell<Option<Retained<NSTimer>>>,
  /// Service workers cannot be kept from what the rules forbid: then there is no door.
  is_open_to_workers: Cell<bool>,
  tabs: RefCell<Vec<There>>,
}

thread_local! {
  /// Wishes count for the whole app: a store can go and come again.
  static LAST_WISH: Cell<u64> = const { Cell::new(0) };
  static KNOWN: RefCell<Known> = const { RefCell::new(Known::None) };
}

/// None for what WebKit did not take.
#[derive(Clone, Default)]
struct Lists {
  here: Option<Retained<WKContentRuleList>>,
  elsewhere: Option<Retained<WKContentRuleList>>,
}

enum Known {
  None,
  /// WebKit reads them, and these wait.
  Read(Vec<Box<dyn FnOnce()>>),
  Are(Lists),
}

/// Has WebKit read rules, and gives them to `then`.
fn reads(name: &str, rules: &str, then: impl FnOnce(Option<Retained<WKContentRuleList>>) + 'static) {
  let store = MainThreadMarker::new().and_then(|mtm| unsafe { WKContentRuleListStore::defaultStore(mtm) });
  let Some(store) = store else {
    return then(None);
  };
  let then = Cell::new(Some(then));
  let done = RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
    // SAFETY: WebKit gives one of them, which is there while the block runs.
    let (list, error) = unsafe { (Retained::retain(list), error.as_ref()) };
    if let Some(error) = error {
      eprintln!("talia: no rules for pages: {}", error.localizedDescription());
    }
    if let Some(then) = then.take() {
      then(list);
    }
  });
  unsafe {
    store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
      Some(&NSString::from_str(name)),
      Some(&NSString::from_str(rules)),
      Some(&done),
    );
  }
}

/// Calls `then` when the rules are read, or were not taken.
fn with_rules(rules: &Rules, then: impl FnOnce() + 'static) {
  let mut waits = Some(Box::new(then) as Box<dyn FnOnce()>);
  let is_first = KNOWN.with_borrow_mut(|known| match known {
    Known::None => {
      *known = Known::Read(waits.take().into_iter().collect());
      true
    }
    Known::Read(all) => {
      all.extend(waits.take());
      false
    }
    Known::Are(_) => false,
  });
  if let Some(then) = waits {
    return then();
  }
  if !is_first {
    return;
  }
  let elsewhere = rules.elsewhere.clone();
  reads("talia-here", &rules.here, move |here| {
    reads("talia-elsewhere", &elsewhere, move |elsewhere| {
      let are = Known::Are(Lists { here, elsewhere });
      let waits = KNOWN.with_borrow_mut(|known| std::mem::replace(known, are));
      if let Known::Read(waits) = waits {
        waits.into_iter().for_each(|then| then());
      }
    });
  });
}

fn the_rules() -> Lists {
  KNOWN.with_borrow(|known| match known {
    Known::Are(lists) => lists.clone(),
    _ => Lists::default(),
  })
}

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
  fn nw_endpoint_create_host(host: *const c_char, port: *const c_char) -> *mut AnyObject;
}

unsafe extern "C" {
  fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// A function of the system's that is there since macOS 14: a program that names it does not start
/// before that.
fn newer(name: &CStr) -> Option<NonNull<c_void>> {
  // `RTLD_DEFAULT`
  let all = -2_isize as *mut c_void;
  NonNull::new(unsafe { dlsym(all, name.as_ptr()) })
}

/// Whether a store of this macOS takes a proxy of ours.
pub(super) fn takes_proxy() -> bool {
  available!(macos = 14.0)
}

/// Where a proxy is, and who asks it. Of the web's names only those of [`Names`] go there.
fn proxy(at: (&str, &str), who: Option<(&str, &str)>) -> Option<Retained<AnyObject>> {
  if !takes_proxy() {
    return None;
  }
  type Makes = unsafe extern "C" fn(*mut AnyObject) -> *mut AnyObject;
  type Keyed = unsafe extern "C" fn(*mut AnyObject, *const c_char, *const c_char);
  type Named = unsafe extern "C" fn(*mut AnyObject, *const c_char);
  type Falls = unsafe extern "C" fn(*mut AnyObject, bool);
  let text = |words: &str| CString::new(words).ok();
  let (host, port) = (text(at.0)?, text(at.1)?);
  // SAFETY: these are the types that `Network/proxy_config.h` has for them. What a "create" gives is
  // ours, and all of Network's things are objects.
  unsafe {
    let makes: Makes = std::mem::transmute(newer(c"nw_proxy_config_create_socksv5")?);
    let keyed: Keyed = std::mem::transmute(newer(c"nw_proxy_config_set_username_and_password")?);
    let named: Named = std::mem::transmute(newer(c"nw_proxy_config_add_match_domain")?);
    let falls: Falls = std::mem::transmute(newer(c"nw_proxy_config_set_failover_allowed")?);
    let endpoint = Retained::from_raw(nw_endpoint_create_host(host.as_ptr(), port.as_ptr()))?;
    let proxy = Retained::from_raw(makes(Retained::as_ptr(&endpoint).cast_mut()))?;
    let of = Retained::as_ptr(&proxy).cast_mut();
    if let Some((name, key)) = who {
      let (name, key) = (text(name)?, text(key)?);
      keyed(of, name.as_ptr(), key.as_ptr());
    }
    named(of, c"localhost".as_ptr());
    falls(of, false);
    Some(proxy)
  }
}

/// The parts of `socks5://name:key@host:port`.
fn read(address: &str) -> Option<((&str, &str), (&str, &str))> {
  let (who, at) = address.strip_prefix("socks5://")?.split_once('@')?;
  Some((at.rsplit_once(':')?, who.split_once(':')?))
}

/// Whether it was taken.
fn goes_by(store: &WKWebsiteDataStore, proxy: Option<Retained<AnyObject>>) -> bool {
  if !takes_proxy() {
    return false;
  }
  let all = proxy.map_or_else(NSArray::new, |proxy| NSArray::from_retained_slice(&[proxy]));
  // SAFETY: it is there since macOS 14 and takes proxies of Network's.
  let (): () = unsafe { msg_send![store, setProxyConfigurations: &*all] };
  true
}

fn goes_nowhere(store: &WKWebsiteDataStore) {
  goes_by(store, proxy(("127.0.0.1", &nowhere()), None));
}

/// The WebKit that this app runs with: 624 for "21624.5.1", which is that of Safari 26.4. An older macOS
/// keeps its own for apps when it gets a newer Safari.
fn webkit() -> u32 {
  let version = unsafe { NSBundle::bundleForClass(WKWebView::class()) }
    .objectForInfoDictionaryKey(ns_string!("CFBundleVersion"))
    .and_then(|version| version.downcast::<NSString>().ok());
  let version = version.map_or_else(String::new, |version| version.to_string());
  let first = version.split('.').next().and_then(|first| first.parse::<u32>().ok());
  first.unwrap_or_default() % 1000
}

/// Lets pages have service workers or not. They run on when their page is gone and ask for what they
/// like, and in an older WebKit the rules do not hold for them. False when it cannot be said, which
/// WebKit has no public way for.
fn lets_workers(preferences: &WKPreferences, are: bool) -> bool {
  if webkit() >= RULES_HOLD_FOR_WORKERS {
    return true;
  }
  let class = WKPreferences::class();
  // The first is the class's own, which only its metaclass says.
  if !class.metaclass().responds_to(sel!(_features))
    || !preferences.respondsToSelector(sel!(_setEnabled:forFeature:))
  {
    return false;
  }
  // SAFETY: as `WKPreferencesPrivate.h` has them: a list of `_WKFeature`, each with a `key`, and what
  // sets one of them. Both are there, and this is the main thread, as for all of a view's.
  unsafe {
    let all: Option<Retained<NSArray<AnyObject>>> = msg_send![class, _features];
    let Some(all) = all else { return false };
    for one in all.iter() {
      let responds: bool = msg_send![&*one, respondsToSelector: sel!(key)];
      if !responds {
        return false;
      }
      let key: Option<Retained<NSString>> = msg_send![&*one, key];
      if key.is_some_and(|key| key.to_string() == "ServiceWorkersEnabled") {
        let (): () = msg_send![preferences, _setEnabled: are, forFeature: &*one];
        return true;
      }
    }
  }
  false
}

impl Far {
  pub(super) fn new(store: &WKWebsiteDataStore, names: Box<dyn Names>, rules: Rules, is_here: bool) -> Self {
    if !is_here {
      goes_nowhere(store);
    }
    Self {
      names,
      rules,
      is_here: Cell::new(is_here),
      way: Cell::new(Way::Shut),
      wish: Cell::new(0),
      wishes: Cell::new(false),
      held: RefCell::default(),
      used: Cell::new(Instant::now()),
      looks: RefCell::default(),
      is_open_to_workers: Cell::new(false),
      tabs: RefCell::default(),
    }
  }

  pub(super) fn leads(&self, address: &str) -> Lead {
    if !self.is_here.get() {
      return self.names.leads(address);
    }
    // One from before that was known.
    self.names.shown(address).map_or(Lead::Elsewhere, Lead::Under)
  }

  pub(super) fn follows(&self, first: &str, from: &str, to: &str) -> bool {
    if self.is_here.get() {
      return self.leads(to) == Lead::Elsewhere;
    }
    self.names.follows(first, from, to)
  }

  pub(super) fn shown(&self, address: &str) -> Option<String> {
    self.names.shown(address)
  }

  pub(super) fn is_open(&self) -> bool {
    self.way.get() == Way::Open
  }

  /// Has the rules hold for this view, and calls `then` once they do: what it loads before could ask
  /// what it must not.
  pub(super) fn keeps(self: &Rc<Self>, view: &Retained<View>, then: impl FnOnce() + 'static) {
    let (far, view) = (Rc::downgrade(self), objc2::rc::Weak::from_retained(view));
    with_rules(&self.rules, move || {
      if let (Some(far), Some(view)) = (far.upgrade(), view.load()) {
        far.rules_hold(&view);
        then();
      }
    });
  }

  /// Whether WebKit refused the rules without which nothing is loaded.
  pub(super) fn has_no_rules(&self) -> bool {
    KNOWN.with_borrow(|known| {
      matches!(known, Known::Are(lists) if lists.here.is_none() || lists.elsewhere.is_none())
    })
  }

  /// Whether other sites are kept out.
  fn is_guarded(&self) -> bool {
    the_rules().elsewhere.is_some() && !self.is_open_to_workers.get()
  }

  /// False when there are none that could.
  pub(super) fn rules_hold(&self, view: &WKWebView) -> bool {
    let lists = the_rules();
    // SAFETY: of a view, on the main thread.
    unsafe {
      let of = view.configuration().userContentController();
      let (holds, ends) = if self.is_here.get() {
        (&lists.here, &lists.elsewhere)
      } else {
        (&lists.elsewhere, &lists.here)
      };
      // Never without either. A page's new tab has it from the one it came from, and a second time
      // is as once.
      if let Some(list) = holds {
        of.addContentRuleList(list);
      }
      if let Some(list) = ends {
        of.removeContentRuleList(list);
      }
      if !lets_workers(&view.configuration().preferences(), self.is_here.get())
        && !self.is_open_to_workers.replace(true)
      {
        eprintln!("talia: no way to localhost: WebKit {} does not say how to have no service workers", webkit());
      }
      holds.is_some()
    }
  }

  pub(super) fn comes(&self, state: &Rc<State>, view: &Retained<View>) {
    self.tabs.borrow_mut().push(There {
      state: Rc::downgrade(state),
      view: objc2::rc::Weak::from_retained(view),
    });
  }

  /// The tab is closed.
  pub(super) fn leaves(&self, state: &Rc<State>, store: &WKWebsiteDataStore) {
    self.forgets(state);
    let is_last = {
      let mut tabs = self.tabs.borrow_mut();
      tabs.retain(|one| one.state.strong_count() > 0 && one.state.as_ptr() != Rc::as_ptr(state));
      tabs.is_empty()
    };
    // The app shuts the door then, and does not say so.
    if is_last && !self.is_here.get() {
      self.shuts(store);
    }
  }

  fn shuts(&self, store: &WKWebsiteDataStore) {
    self.wishes.set(false);
    if self.way.replace(Way::Shut) == Way::Open {
      goes_nowhere(store);
    }
    if let Some(timer) = self.looks.take() {
      timer.invalidate();
    }
  }

  /// The tab goes somewhere else, or nowhere.
  pub(super) fn forgets(&self, state: &Rc<State>) {
    let of = |one: &mut Held| one.tab.as_ptr() == Rc::as_ptr(state);
    let held: Vec<_> = self.held.borrow_mut().extract_if(.., of).collect();
    drop(held);
  }

  /// A tab goes there and waits for the door.
  pub(super) fn holds(
    self: &Rc<Self>,
    state: &Rc<State>,
    view: Retained<View>,
    decision: Decision,
    address: String,
    store: &Retained<WKWebsiteDataStore>,
  ) {
    self.forgets(state);
    self.held.borrow_mut().push(Held {
      tab: Rc::downgrade(state),
      view,
      decision,
      address,
    });
    self.used.set(Instant::now());
    if self.looks.borrow().is_none() {
      let (far, of) = (Rc::downgrade(self), store.clone());
      let looks = timer(LOOK, true, move || {
        if let Some(far) = far.upgrade() {
          far.looks(&of);
        }
      });
      self.looks.replace(Some(looks));
    }
    if !self.wishes.replace(true) {
      let wish = LAST_WISH.get() + 1;
      LAST_WISH.set(wish);
      self.wish.set(wish);
    }
    state.say(Said::Local {
      wish: self.wish.get(),
      is_guarded: self.is_guarded(),
    });
  }

  /// The app's answer to a wish: the door's address, or none.
  pub(super) fn door(&self, store: &WKWebsiteDataStore, wish: u64, address: Option<&str>) {
    if self.is_here.get() {
      return;
    }
    if wish != self.wish.get() || self.way.get() == Way::Shut && !self.wishes.get() {
      return self.says_free(wish);
    }
    self.wishes.set(false);
    let there = address
      .filter(|_| self.is_guarded())
      .and_then(read)
      .and_then(|(at, who)| proxy(at, Some(who)));
    let is_open = there.is_some_and(|there| goes_by(store, Some(there)));
    if !is_open && address.is_some() {
      let guarded = self.is_guarded();
      eprintln!("talia: no way to localhost: other sites are kept out {guarded}, a proxy is taken {}", takes_proxy());
    }
    if is_open {
      self.way.set(Way::Open);
    } else if self.way.get() == Way::Open {
      self.way.set(Way::Lost);
      goes_nowhere(store);
    }
    self.used.set(Instant::now());
    let held = self.held.take();
    for one in held {
      if is_open {
        one.decision.is(super::tab::GOES_ON);
        continue;
      }
      one.decision.is(WKNavigationActionPolicy::Cancel);
      if let Some(tab) = one.tab.upgrade() {
        tab.goes_not(&one.address);
      }
    }
  }

  fn says_free(&self, wish: u64) {
    let tabs = self.tabs.borrow();
    let tab = tabs.iter().find_map(|one| one.state.upgrade());
    drop(tabs);
    if let Some(tab) = tab {
      tab.say(Said::Free(wish));
    }
  }

  fn is_used(&self) -> bool {
    let is_there = |view: &View| {
      let address = super::tab::address(unsafe { view.URL() });
      self.names.shown(&address).is_some()
    };
    !self.held.borrow().is_empty()
      || self.tabs.borrow().iter().any(|one| {
        let is_left = (one.state.upgrade()).is_some_and(|state| state.is_there.get() || state.loads_there());
        is_left || one.view.load().is_some_and(|view| is_there(&view))
      })
  }

  fn looks(&self, store: &WKWebsiteDataStore) {
    if self.is_used() {
      self.used.set(Instant::now());
    } else if self.used.get().elapsed() >= LINGER {
      let wish = self.wish.get();
      self.shuts(store);
      // After it: nobody comes to a door that is not there any more.
      self.says_free(wish);
    }
  }

  /// Whether the server is on this computer, which is known some time after its first tab.
  pub(super) fn is_here(self: &Rc<Self>, store: &WKWebsiteDataStore, is: bool) {
    if self.is_here.replace(is) == is {
      return;
    }
    let views: Vec<_> = self.tabs.borrow().iter().filter_map(|one| one.view.load()).collect();
    if !is {
      goes_nowhere(store);
      for view in views {
        self.keeps(&view, || {});
      }
      return;
    }
    self.shuts(store);
    goes_by(store, None);
    let held = self.held.take();
    let mut goes: Vec<_> = { held.iter() }.map(|one| (one.view.clone(), one.address.clone())).collect();
    drop(held);
    for view in views {
      self.rules_hold(&view);
      // It has a name that nothing leads to any more.
      let address = super::tab::address(unsafe { view.URL() });
      if goes.iter().all(|(of, _)| !std::ptr::eq(&**of, &*view)) {
        goes.push((view, address));
      }
    }
    for (view, address) in goes {
      if let Some(own) = self.names.shown(&address) {
        super::tab::loads(&view, &own);
      }
    }
  }
}
