//! talia: a tab in which the server works for an agent. What is done is worked out in the app
//! (`client/src/browser/driver.rs`): this carries words to a script in a world of its own and back,
//! gives the page a press and a key as the person's, and takes its picture.
//!
//! While work goes on and nobody looks at the tab, it stands in a window of ours far from every
//! screen: a page that is in no window draws nothing and takes no press.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::null_mut;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::{
  NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSColor, NSEvent, NSEventMask,
  NSEventModifierFlags, NSEventType, NSImage, NSMenu, NSMenuDidBeginTrackingNotification, NSResponder,
  NSScreen, NSView, NSWindow,
  NSWindowCollectionBehavior, NSWindowDidBecomeKeyNotification, NSWindowStyleMask,
};
use objc2_foundation::{
  MainThreadMarker, NSDataBase64EncodingOptions, NSDictionary, NSError, NSNotification, NSNotificationCenter,
  NSObjectProtocol, NSPoint, NSProcessInfo, NSRect, NSSize, NSString, ns_string,
};
use objc2_web_kit::{
  WKContentWorld, WKScriptMessage, WKScriptMessageHandlerWithReply, WKSnapshotConfiguration,
  WKUserContentController, WKUserScript, WKUserScriptInjectionTime,
};

use super::tab::{Edit, Said, State, View, once};

/// Questions of a tab that are open. Each of its frames has one, and what it says has one until the
/// app has it.
const MOST_QUESTIONS: usize = 4096;
const LONGEST_WORDS: usize = 64 * 1024 * 1024;
/// Where no screen is.
const FAR: f64 = -20000.0;
/// The page says that its process ended, or else this says it after so many seconds.
const ENDS: f64 = 0.5;

/// The scripts of a tab that is driven, and where the first of them runs.
#[derive(Clone, Copy, Debug)]
pub struct Scripts {
  pub page: &'static str,
  pub world: &'static str,
  /// The name under which it finds this.
  pub port: &'static str,
  /// For the page's own world.
  pub console: &'static str,
}

/// The pointer, where the page counts from: its own corner, before the zoom.
#[derive(Clone, Copy, Debug)]
pub struct Point {
  pub press: Press,
  pub x: f64,
  pub y: f64,
  pub button: Button,
  /// The one that is held on the way.
  pub held: Option<Button>,
  pub clicks: u32,
  /// Alt, Control, Command, Shift.
  pub holds: [bool; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
  Move,
  Down,
  Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
  Left,
  Middle,
  Right,
}

#[derive(Clone, Debug)]
pub struct Stroke {
  pub is_down: bool,
  /// What the key is for AppKit: its sign, or one of the private ones for a key that has none.
  pub sign: String,
  pub code: u16,
  pub holds: [bool; 4],
  /// What the menu bar does with it once the page left it.
  pub edit: Option<MenuEdit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuEdit {
  SelectAll,
  Undo,
  Redo,
}

thread_local! {
  /// Which drive pressed, typed or ran a script last, by its address; none once the person did.
  static LAST: Cell<usize> = const { Cell::new(0) };
}

/// After these seconds the list of a `<select>` that an agent opened is closed. As it opens it cannot be:
/// AppKit then waits for its end for ever. So it is done from within, and again if that was too soon.
const CLOSES: [f64; 3] = [0.0, 0.1, 0.5];

/// WebKit shows the list of a `<select>` as the menu of a button.
fn is_list(menu: &NSMenu) -> bool {
  let last = menu.numberOfItems() - 1;
  if last < 0 {
    return false;
  }
  let target = menu.itemAtIndex(last).and_then(|item| unsafe { item.target() });
  target.is_some_and(|target| target.class().name() == c"NSPopUpButtonCell")
}

type Reply = RcBlock<dyn Fn(*mut AnyObject, *mut NSString)>;

pub(super) struct Drive {
  scripts: Scripts,
  questions: RefCell<HashMap<u64, Reply>>,
  asked: Cell<u64>,
  pub(super) status: Cell<Option<u16>>,
  /// The last press was an agent's: the page's menu, which would hold the app, does not open for it.
  pub(super) presses: Cell<bool>,
  /// This key is an agent's, and the page has it now.
  pub(super) types: Cell<bool>,
  /// What the script in the page says that it opens now.
  pub(super) opens: Cell<Opens>,
  /// When the last press was, if with Shift, in whichever frame.
  shifted: Cell<Option<Instant>>,
  /// The app was told of the end that [`Drive::kill`] made.
  is_killed: Cell<bool>,
  strokes: RefCell<Vec<(Retained<NSEvent>, Option<MenuEdit>)>>,
  monitor: RefCell<Option<Retained<AnyObject>>>,
  lists: RefCell<Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
  view: RefCell<objc2::rc::Weak<View>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Opens {
  #[default]
  Unsaid,
  Tab,
  Window,
}

/// `{"of":"<name>","opens":"tab"}` of a frame before the page's script opens one, and "none" after that;
/// "window" where Shift makes one of whatever is opened.
fn is_opening(words: &str) -> Option<Opens> {
  let (frame, what) = words.strip_prefix(r#"{"of":""#)?.split_once(r#"","opens":""#)?;
  let is_name = frame.bytes().all(|sign| sign.is_ascii_alphanumeric());
  is_name.then_some(match what {
    r#"tab"}"# => Opens::Tab,
    r#"window"}"# => Opens::Window,
    _ => Opens::Unsaid,
  })
}

/// Keys of an agent that WebKit may still give back.
const MOST_STROKES: usize = 64;

fn flags([alt, control, command, shift]: [bool; 4]) -> NSEventModifierFlags {
  let mut flags = NSEventModifierFlags::empty();
  flags.set(NSEventModifierFlags::Option, alt);
  flags.set(NSEventModifierFlags::Control, control);
  flags.set(NSEventModifierFlags::Command, command);
  flags.set(NSEventModifierFlags::Shift, shift);
  flags
}

fn error_words(error: *mut NSError) -> String {
  // SAFETY: WebKit gives one that is there while its block runs, or none.
  let Some(error) = (unsafe { error.as_ref() }) else {
    return "The page did not answer".to_owned();
  };
  let thrown = error
    .userInfo()
    .objectForKey(ns_string!("WKJavaScriptExceptionMessage"))
    .and_then(|words| words.downcast::<NSString>().ok());
  thrown.map_or_else(|| error.localizedDescription().to_string(), |words| words.to_string())
}

fn png(image: *mut NSImage) -> Option<String> {
  // SAFETY: as above.
  let tiff = unsafe { image.as_ref() }?.TIFFRepresentation()?;
  let bits = NSBitmapImageRep::imageRepWithData(&tiff)?;
  // SAFETY: no property is given, so none has a wrong kind.
  let png = unsafe {
    bits.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
  }?;
  Some(png.base64EncodedStringWithOptions(NSDataBase64EncodingOptions::empty()).to_string())
}

impl Drive {
  pub(super) fn new(scripts: Scripts) -> Rc<Self> {
    Rc::new(Self {
      scripts,
      questions: RefCell::default(),
      asked: Cell::new(0),
      status: Cell::new(None),
      presses: Cell::new(false),
      types: Cell::new(false),
      opens: Cell::default(),
      shifted: Cell::new(None),
      is_killed: Cell::new(false),
      strokes: RefCell::default(),
      monitor: RefCell::default(),
      lists: RefCell::default(),
      view: RefCell::default(),
    })
  }

  pub(super) fn listens(self: &Rc<Self>, state: &Rc<State>, view: &View) {
    let mtm = view.mtm();
    self.view.replace(objc2::rc::Weak::new(view));
    let content = unsafe { view.configuration().userContentController() };
    let scripts = &self.scripts;
    let words = NSString::from_str;
    let port = mtm.alloc::<Port>().set_ivars(PortIvars {
      state: Rc::downgrade(state),
      drive: Rc::downgrade(self),
    });
    let port: Retained<Port> = unsafe { msg_send![super(port), init] };
    // SAFETY: on the main thread, with a handler that has the one method asked for.
    unsafe {
      let own = WKContentWorld::worldWithName(&words(scripts.world), mtm);
      let pages = WKContentWorld::pageWorld(mtm);
      content.addScriptMessageHandlerWithReply_contentWorld_name(
        ProtocolObject::from_ref(&*port),
        &own,
        &words(scripts.port),
      );
      for (script, world) in [(scripts.page, &own), (scripts.console, &pages)] {
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
          mtm.alloc(),
          &words(script),
          WKUserScriptInjectionTime::AtDocumentStart,
          false,
          world,
        );
        content.addUserScript(&script);
      }
    }
    let weak = Rc::downgrade(self);
    // A key that the page left comes once more, to the app as a whole: it would go to whatever has the
    // keyboard there, and as a shortcut to the menu bar. All else that comes here is the person's: what an
    // agent does is given to the page itself.
    let hears = RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
      // SAFETY: AppKit gives one that is there while the block runs.
      let one = unsafe { event.as_ref() };
      let is_key = one.r#type() == NSEventType::KeyDown;
      if is_key && weak.upgrade().is_some_and(|drive| drive.came_back(one)) {
        return null_mut();
      }
      // Another tab's agent has its key back: it is of no window, or of that one's room.
      let of = MainThreadMarker::new().and_then(|mtm| one.window(mtm));
      if !is_key || of.is_some_and(|of| of.downcast_ref::<Room>().is_none()) {
        LAST.set(0);
      }
      event.as_ptr()
    });
    // SAFETY: the block gives back the event it was given, or none.
    let monitor = unsafe {
      let all = NSEventMask::KeyDown
        | NSEventMask::LeftMouseDown
        | NSEventMask::RightMouseDown
        | NSEventMask::OtherMouseDown;
      NSEvent::addLocalMonitorForEventsMatchingMask_handler(all, &hears)
    };
    self.monitor.replace(monitor);
    // The list holds the whole app until the person closes it, wherever the tab is.
    let weak = Rc::downgrade(self);
    let opens = RcBlock::new(move |news: std::ptr::NonNull<NSNotification>| {
      let is_ours = weak.upgrade().is_some_and(|drive| drive.is_agents());
      // SAFETY: AppKit gives one that is there while the block runs.
      let of = unsafe { news.as_ref() }.object();
      let menu = of.and_then(|of| of.downcast::<NSMenu>().ok());
      if let Some(menu) = menu.filter(|menu| is_ours && is_list(menu)) {
        for after in CLOSES {
          let menu = menu.clone();
          let _ = once(after, move || menu.cancelTrackingWithoutAnimation());
        }
      }
    });
    // SAFETY: AppKit says it on this thread, where the block was made.
    let lists = unsafe {
      NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
        Some(NSMenuDidBeginTrackingNotification),
        None,
        None,
        &opens,
      )
    };
    self.lists.replace(Some(lists));
  }

  fn address(&self) -> usize {
    std::ptr::from_ref(self).addr()
  }

  pub(super) fn is_agents(&self) -> bool {
    LAST.get() == self.address()
  }

  pub(super) fn scripts(&self) -> Scripts {
    self.scripts
  }

  /// The page gets this event. A press says it anew, and the end of one only that Shift is held by now:
  /// Chromium goes by that.
  pub(super) fn shifts(&self, event: &NSEvent) {
    if event.modifierFlags().contains(NSEventModifierFlags::Shift) {
      self.shifted.set(Some(Instant::now()));
    } else if event.r#type() != NSEventType::LeftMouseUp {
      self.shifted.set(None);
    }
  }

  /// What the page opens now, by its script and by Shift. That it is a tab counts once.
  pub(super) fn opens(&self) -> Opens {
    let what = self.opens.get();
    if what == Opens::Tab {
      self.opens.set(Opens::Unsaid);
    }
    if self.shifted.get().is_some() { Opens::Window } else { what }
  }

  fn acts(&self) {
    LAST.set(self.address());
  }

  fn hears(&self, words: String, reply: &DynBlock<dyn Fn(*mut AnyObject, *mut NSString)>) -> Option<Said> {
    let mut questions = self.questions.borrow_mut();
    // One that is not kept is refused.
    if words.len() > LONGEST_WORDS || questions.len() >= MOST_QUESTIONS {
      return None;
    }
    let number = self.asked.get() + 1;
    self.asked.set(number);
    questions.insert(number, reply.copy());
    Some(Said::Words(number, words))
  }

  pub(super) fn replies(&self, question: u64, words: &str) {
    let reply = self.questions.borrow_mut().remove(&question);
    if let Some(reply) = reply {
      let words = NSString::from_str(words);
      reply.call((Retained::as_ptr(&words).cast_mut().cast(), null_mut()));
    }
  }

  /// The page has no use for the key. True when it was an agent's.
  fn came_back(&self, event: &NSEvent) -> bool {
    let edit = {
      let mut strokes = self.strokes.borrow_mut();
      let Some(at) = strokes.iter().position(|(one, _)| std::ptr::eq(&**one, event)) else {
        return false;
      };
      strokes.remove(at).1
    };
    if let (Some(edit), Some(view)) = (edit, self.view()) {
      view.edits(match edit {
        MenuEdit::SelectAll => Edit::SelectAll,
        MenuEdit::Undo => Edit::Undo,
        MenuEdit::Redo => Edit::Redo,
      });
    }
    true
  }

  fn view(&self) -> Option<Retained<View>> {
    self.view.borrow().load()
  }

  pub(super) fn runs(&self, state: &Rc<State>, number: u64, body: &str) {
    let Some(view) = self.view() else { return };
    self.acts();
    // It is of no press, unless there was one right now that the page still has to do with.
    if self.shifted.get().is_some_and(|at| at.elapsed() > Duration::from_secs(1)) {
      self.shifted.set(None);
    }
    let state = Rc::downgrade(state);
    let done = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
      let Some(state) = state.upgrade() else { return };
      // SAFETY: WebKit gives a value that is there while the block runs, or none.
      let words = unsafe { value.as_ref() }.and_then(|value| value.downcast_ref::<NSString>());
      let ran = words.map(ToString::to_string).ok_or_else(|| error_words(error));
      state.say(Said::Ran(number, ran));
    });
    // SAFETY: on the main thread, and without arguments.
    unsafe {
      view.callAsyncJavaScript_arguments_inFrame_inContentWorld_completionHandler(
        &NSString::from_str(body),
        None,
        None,
        &WKContentWorld::pageWorld(view.mtm()),
        Some(&done),
      );
    }
  }

  pub(super) fn pictures(&self, state: &Rc<State>, number: u64) {
    let Some(view) = self.view() else { return };
    let state = Rc::downgrade(state);
    let done = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
      if let Some(state) = state.upgrade() {
        state.say(Said::Pictured(number, png(image).ok_or_else(|| error_words(error))));
      }
    });
    // SAFETY: on the main thread.
    unsafe {
      let how = WKSnapshotConfiguration::new(view.mtm());
      // The page is asked for what it has now: one that nobody sees is not drawn anew.
      how.setAfterScreenUpdates(false);
      view.takeSnapshotWithConfiguration_completionHandler(Some(&how), &done);
    }
  }

  pub(super) fn points(&self, at: &Point) {
    let Some((view, window)) = self.view().and_then(|view| view.window().map(|window| (view, window))) else {
      return;
    };
    // SAFETY: plain values of a web view's, on the main thread.
    let zoom = unsafe {
      // Two fingers of the person's made the page larger, and it would be met beside what is meant.
      if (view.magnification() - 1.0).abs() > 1e-6 {
        view.setMagnification(1.0);
      }
      view.pageZoom()
    };
    let (x, y) = (at.x * zoom, at.y * zoom);
    let height = view.bounds().size.height;
    let y = if view.isFlipped() { y } else { height - y };
    let place = view.convertPoint_toView(NSPoint::new(x, y), None);
    let kind = match (at.press, at.held.unwrap_or(at.button)) {
      (Press::Move, _) if at.held.is_none() => NSEventType::MouseMoved,
      (Press::Move, Button::Left) => NSEventType::LeftMouseDragged,
      (Press::Move, Button::Right) => NSEventType::RightMouseDragged,
      (Press::Move, Button::Middle) => NSEventType::OtherMouseDragged,
      (Press::Down, _) => match at.button {
        Button::Left => NSEventType::LeftMouseDown,
        Button::Right => NSEventType::RightMouseDown,
        Button::Middle => NSEventType::OtherMouseDown,
      },
      (Press::Up, _) => match at.button {
        Button::Left => NSEventType::LeftMouseUp,
        Button::Right => NSEventType::RightMouseUp,
        Button::Middle => NSEventType::OtherMouseUp,
      },
    };
    let is_move = at.press == Press::Move;
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
      kind,
      place,
      flags(at.holds),
      NSProcessInfo::processInfo().systemUptime(),
      window.windowNumber(),
      None,
      0,
      if is_move { 0 } else { at.clicks as isize },
      if at.press == Press::Down { 1.0 } else { 0.0 },
    );
    let Some(event) = event else { return };
    if at.press == Press::Down {
      self.acts();
      self.presses.set(true);
    }
    match kind {
      // WebKit hears it from its own tracking area only.
      NSEventType::MouseMoved => moves(&view, &event),
      NSEventType::LeftMouseDragged => view.mouseDragged(&event),
      NSEventType::RightMouseDragged => view.rightMouseDragged(&event),
      NSEventType::OtherMouseDragged => view.otherMouseDragged(&event),
      NSEventType::LeftMouseDown => view.agent_presses(|| view.mouseDown(&event)),
      NSEventType::RightMouseDown => view.agent_presses(|| view.rightMouseDown(&event)),
      NSEventType::OtherMouseDown => view.agent_presses(|| view.otherMouseDown(&event)),
      NSEventType::LeftMouseUp => view.mouseUp(&event),
      NSEventType::RightMouseUp => view.rightMouseUp(&event),
      _ => view.otherMouseUp(&event),
    }
  }

  pub(super) fn strikes(&self, stroke: &Stroke) {
    let Some(view) = self.view() else { return };
    let signs = NSString::from_str(&stroke.sign);
    let kind = if stroke.is_down { NSEventType::KeyDown } else { NSEventType::KeyUp };
    // Of no window: if it came back in spite of all, no other view would be given it.
    let number = view.away().number();
    let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
      kind,
      NSPoint::new(0.0, 0.0),
      flags(stroke.holds),
      NSProcessInfo::processInfo().systemUptime(),
      number,
      None,
      &signs,
      &signs,
      false,
      stroke.code,
    );
    let Some(event) = event else { return };
    if !stroke.is_down {
      return view.keyUp(&event);
    }
    let old = {
      let mut strokes = self.strokes.borrow_mut();
      strokes.push((event.clone(), stroke.edit));
      (strokes.len() > MOST_STROKES).then(|| strokes.remove(0))
    };
    drop(old);
    self.acts();
    self.types.set(true);
    view.keyDown(&event);
    self.types.set(false);
  }

  /// Ends the page's process, which holds on to a script.
  pub(super) fn kill(self: &Rc<Self>, state: &Rc<State>) {
    let Some(view) = self.view() else { return };
    let kills = sel!(_killWebContentProcessAndResetState);
    if !view.respondsToSelector(kills) {
      return;
    }
    self.is_killed.set(true);
    // SAFETY: WebKit has it, without arguments and result.
    let (): () = unsafe { msg_send![&view, _killWebContentProcessAndResetState] };
    let (drive, state) = (Rc::downgrade(self), Rc::downgrade(state));
    let _ = once(ENDS, move || {
      if let (Some(drive), Some(state)) = (drive.upgrade(), state.upgrade())
        && drive.is_killed.get()
      {
        state.crashed();
      }
    });
  }

  pub(super) fn ended(&self) {
    self.is_killed.set(false);
    let questions = self.questions.take();
    drop(questions);
  }

  pub(super) fn ends(&self, content: &WKUserContentController) {
    let scripts = &self.scripts;
    // SAFETY: on the main thread, with what `listens` gave it.
    unsafe {
      let own = WKContentWorld::worldWithName(&NSString::from_str(scripts.world), content.mtm());
      content.removeScriptMessageHandlerForName_contentWorld(&NSString::from_str(scripts.port), &own);
      content.removeAllUserScripts();
    }
    let monitor = self.monitor.take();
    if let Some(monitor) = monitor {
      // SAFETY: it is one of AppKit's, taken away once.
      unsafe { NSEvent::removeMonitor(&monitor) };
    }
    let lists = self.lists.take();
    if let Some(lists) = lists {
      // SAFETY: it is the one that `listens` was given, taken away once.
      unsafe { NSNotificationCenter::defaultCenter().removeObserver(lists.as_ref()) };
    }
    self.ended();
  }
}

/// Where a tab goes on that is worked in or recorded while nobody looks at it: a window of its own.
#[derive(Default)]
pub(super) struct Away {
  room: RefCell<Option<Retained<Room>>>,
}

impl Away {
  /// The window's, or none.
  fn number(&self) -> isize {
    self.room.borrow().as_ref().map_or(0, |room| room.windowNumber())
  }

  pub(super) fn goes(&self, view: &View, (width, height): (f64, f64)) {
    let size = NSSize::new(width, height);
    let room = {
      let mut room = self.room.borrow_mut();
      room.get_or_insert_with(|| Room::new(view.mtm(), size)).clone()
    };
    room.setContentSize(size);
    if let Some(all) = room.contentView() {
      all.addSubview(view);
      view.setFrame(all.bounds());
    }
    room.setFrameOrigin(NSPoint::new(FAR, FAR));
    room.orderBack(None);
    room.makeFirstResponder(Some(view));
    // SAFETY: AppKit's own name for it, with the window it is of.
    unsafe {
      NSNotificationCenter::defaultCenter()
        .postNotificationName_object(NSWindowDidBecomeKeyNotification, Some(&room));
    }
  }

  /// It is needed there no more, or is looked at.
  pub(super) fn comes_back(&self) {
    if let Some(room) = &*self.room.borrow() {
      room.orderOut(None);
    }
  }

  pub(super) fn ends(&self) {
    let room = self.room.take();
    if let Some(room) = room {
      room.orderOut(None);
      room.close();
    }
  }
}

/// A page that is worked in or recorded goes on as if it were looked at, also below another window.
pub(super) fn is_kept(view: &View, is: bool, is_driven: bool) {
  if view.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:)) {
    // SAFETY: WebKit has it, and it takes a BOOL.
    let (): () = unsafe { msg_send![view, _setWindowOcclusionDetectionEnabled: !is] };
  }
  // A field that an agent presses has WebKit take the keyboard for the page, and what the person types
  // at that moment, a message, would go there. A press of the person's own is AppKit's to follow.
  if is_driven && view.respondsToSelector(sel!(_setShouldSuppressFirstResponderChanges:)) {
    // SAFETY: as above.
    let (): () = unsafe { msg_send![view, _setShouldSuppressFirstResponderChanges: is] };
  }
}

/// Moves of the pointer come to what WebKit has listen for them, not to its view.
fn moves(view: &View, event: &NSEvent) {
  for area in view.trackingAreas().iter() {
    // SAFETY: an area has an owner or none, which is an object of AppKit's kind.
    let owner: Option<Retained<AnyObject>> = unsafe { msg_send![&area, owner] };
    if let Some(owner) = owner.filter(|owner| !std::ptr::addr_eq(&**owner, view)) {
      let hears: bool = unsafe { msg_send![&owner, respondsToSelector: sel!(mouseMoved:)] };
      if hears {
        let (): () = unsafe { msg_send![&owner, mouseMoved: event] };
        return;
      }
    }
  }
  view.mouseMoved(event);
}

struct PortIvars {
  state: Weak<State>,
  drive: Weak<Drive>,
}

define_class!(
  /// Hears the script of a tab's frames.
  #[unsafe(super(NSObject))]
  #[thread_kind = MainThreadOnly]
  #[name = "TaliaTabPort"]
  #[ivars = PortIvars]
  struct Port;

  unsafe impl NSObjectProtocol for Port {}

  unsafe impl WKScriptMessageHandlerWithReply for Port {
    #[unsafe(method(userContentController:didReceiveScriptMessage:replyHandler:))]
    fn hears(
      &self,
      _content: &WKUserContentController,
      message: &WKScriptMessage,
      reply: &DynBlock<dyn Fn(*mut AnyObject, *mut NSString)>,
    ) {
      let ivars = self.ivars();
      let (Some(state), Some(drive)) = (ivars.state.upgrade(), ivars.drive.upgrade()) else {
        return;
      };
      // A page's new tab has a way of its own.
      let of = unsafe { message.webView() };
      let is_its = of.zip(drive.view()).is_some_and(|(of, view)| std::ptr::addr_eq(&*of, &*view));
      let words = unsafe { message.body() };
      let words = words.downcast_ref::<NSString>().filter(|_| is_its);
      let Some(words) = words.map(ToString::to_string) else {
        return;
      };
      if let Some(what) = is_opening(&words) {
        drive.opens.set(what);
        reply.call((Retained::as_ptr(&NSString::new()).cast_mut().cast(), null_mut()));
      } else if let Some(news) = drive.hears(words, reply) {
        state.say(news);
      }
    }
  }
);

define_class!(
  /// Where a tab stands that is worked in and not looked at. For the page it is the window with the
  /// keyboard; for AppKit it never is.
  #[unsafe(super(NSWindow, NSResponder, NSObject))]
  #[thread_kind = MainThreadOnly]
  #[name = "TaliaTabRoom"]
  pub(super) struct Room;

  impl Room {
    #[unsafe(method(isKeyWindow))]
    fn is_key(&self) -> Bool {
      Bool::YES
    }

    #[unsafe(method(isMainWindow))]
    fn is_main(&self) -> Bool {
      Bool::YES
    }

    #[unsafe(method(canBecomeKeyWindow))]
    fn can_become_key(&self) -> Bool {
      Bool::NO
    }

    #[unsafe(method(canBecomeMainWindow))]
    fn can_become_main(&self) -> Bool {
      Bool::NO
    }

    /// Of itself AppKit would bring it onto a screen.
    #[unsafe(method(constrainFrameRect:toScreen:))]
    fn stays(&self, frame: NSRect, _screen: Option<&NSScreen>) -> NSRect {
      frame
    }

    /// Nothing is done here but what an agent does.
    #[unsafe(method(sendEvent:))]
    fn takes_nothing(&self, _event: &NSEvent) {}

    /// A key that nobody takes makes no sound.
    #[unsafe(method(noResponderFor:))]
    fn is_silent(&self, _what: objc2::runtime::Sel) {}
  }
);

impl Room {
  fn new(mtm: MainThreadMarker, size: NSSize) -> Retained<Self> {
    let frame = NSRect::new(NSPoint::new(FAR, FAR), size);
    let this = mtm.alloc::<Self>().set_ivars(());
    let this: Retained<Self> = unsafe {
      msg_send![
        super(this),
        initWithContentRect: frame,
        styleMask: NSWindowStyleMask::Borderless,
        backing: NSBackingStoreType::Buffered,
        defer: false
      ]
    };
    // SAFETY: it is let go of here only.
    unsafe { this.setReleasedWhenClosed(false) };
    this.setIgnoresMouseEvents(true);
    this.setExcludedFromWindowsMenu(true);
    this.setHasShadow(false);
    this.setBackgroundColor(Some(&NSColor::whiteColor()));
    this.setCollectionBehavior(
      NSWindowCollectionBehavior::Stationary
        | NSWindowCollectionBehavior::IgnoresCycle
        | NSWindowCollectionBehavior::CanJoinAllSpaces,
    );
    this.setContentView(Some(&NSView::initWithFrame(mtm.alloc(), NSRect::new(NSPoint::new(0.0, 0.0), size))));
    this
  }
}
