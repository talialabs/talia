//! Shared state accessible from both the Rust side (`ScriptDocument`) and the
//! JavaScript side (native functions registered with the Boa `Context`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use blitz_dom::{BaseDocument, NodeId};
use boa_engine::object::JsObject;
use boa_engine::{Finalize, JsData, Trace};
use url::Url;

use crate::clock::ScriptClock;
use crate::fetch::ScriptFetcher;
use crate::host::ScriptHost;
use crate::timers::TimerQueue;

/// Prototype objects for the DOM wrapper classes
pub(crate) struct DomProtos {
    pub node: JsObject,
    pub element: JsObject,
    pub character_data: JsObject,
    pub document: JsObject,
    pub event: JsObject,
    pub style: JsObject,
    pub computed_style: JsObject,
}

/// The document's `readyState`
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ReadyState {
    #[default]
    Loading,
    Interactive,
    Complete,
}

impl ReadyState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Interactive => "interactive",
            Self::Complete => "complete",
        }
    }
}

/// An event listener registered via `addEventListener`
#[derive(Clone)]
pub(crate) struct Listener {
    pub callback: JsObject,
    pub capture: bool,
    pub once: bool,
}

pub(crate) type ListenerMap = HashMap<String, Vec<Listener>>;

/// State owned by the script runtime but shared (via `Rc`) with the native
/// functions exposed to JavaScript.
///
/// Note: this struct stores Boa GC handles (`JsObject`s) in ordinary Rust
/// collections. That is sound because Boa GC handles held outside of the GC
/// heap act as roots (they keep their referents alive).
#[derive(Default)]
pub(crate) struct RuntimeState {
    /// Prototypes for DOM wrapper objects. Set once during runtime initialisation.
    pub protos: Option<DomProtos>,
    /// The prototypes of `MouseEvent` and so on, which a script may name something else.
    pub event_interfaces: HashMap<&'static str, JsObject>,
    /// Cache of JS wrapper objects, keyed by node id.
    ///
    /// DOM wrappers must be cached so that a given DOM node is always represented
    /// by the *same* JS object: scripts rely on object identity (`===`) and on
    /// expando properties persisting across accesses.
    pub node_wrappers: HashMap<NodeId, JsObject>,
    /// The document's single JS Selection wrapper.
    pub selection: Option<JsObject>,
    /// Event listeners registered on nodes, keyed by node id then event type.
    pub node_listeners: HashMap<NodeId, ListenerMap>,
    /// Event listeners registered on `window`.
    pub window_listeners: ListenerMap,
    /// Where the pointer is in the window, and how far it went there from where it was before
    pub pointer_at: Option<(f64, f64)>,
    pub pointer_moved: (f64, f64),
    /// Pending timers (`setTimeout`/`setInterval`/`requestAnimationFrame`)
    pub timers: TimerQueue,
    /// The clock driving timer deadlines and `Date`
    pub clock: ScriptClock,
    /// Messages sent from JavaScript to the embedder via the
    /// `__blitz_send_message` native function. Drained with
    /// [`ScriptDocument::take_messages`](crate::ScriptDocument::take_messages).
    pub outbound_messages: Vec<String>,
    /// The value exposed as `document.readyState`
    pub ready_state: ReadyState,
    /// Uncaught JavaScript errors (from script loading/evaluation, event
    /// listeners, timer callbacks and promise jobs). Drained with
    /// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors).
    pub uncaught_errors: Vec<String>,
    /// What the page wrote to its console, and its uncaught errors among it. Drained with
    /// [`ScriptDocument::take_console`](crate::ScriptDocument::take_console).
    pub console: ConsoleMessages,
    /// Set while a window `error` event is being dispatched for an uncaught
    /// exception, so that exceptions thrown by `error` handlers themselves are
    /// only recorded and not re-dispatched
    pub dispatching_error_event: bool,
    /// The document base URL, against which `fetch()` URLs are resolved
    pub base_url: Option<Url>,
    /// Fetcher backing `fetch()` (shared with `<script src>` and module loading)
    pub fetcher: Option<Rc<RefCell<Box<dyn ScriptFetcher>>>>,
    /// Answers `__blitz_host()`. Taken out while it does.
    pub host: Option<Box<dyn ScriptHost>>,
}

/// What a page wrote to its console: the first messages, each cut short, so that a page
/// which logs without end takes no memory with it.
#[derive(Debug, Default)]
pub struct ConsoleMessages {
    /// `log`, `info`, `warning` or `error`, and the text.
    pub messages: Vec<(&'static str, String)>,
    /// How many came after those.
    pub omitted: usize,
}

impl ConsoleMessages {
    const MOST: usize = 20;
    const LONGEST: usize = 500;

    pub(crate) fn push(&mut self, level: &'static str, text: &str) {
        if self.messages.len() == Self::MOST {
            self.omitted += 1;
            return;
        }
        let text = match text.char_indices().nth(Self::LONGEST) {
            Some((end, _)) => format!("{}…", &text[..end]),
            None => text.to_string(),
        };
        self.messages.push((level, text));
    }
}

/// Maximum number of errors stored in [`RuntimeState::uncaught_errors`] between
/// drains, so that memory use is bounded for embedders which never drain them
const MAX_STORED_ERRORS: usize = 256;

impl RuntimeState {
    /// The listeners for events of this name on a node, or on the window.
    pub fn listeners(&mut self, place: Option<NodeId>, name: &str) -> Option<&mut Vec<Listener>> {
        let map = match place {
            Some(node_id) => self.node_listeners.get_mut(&node_id)?,
            None => &mut self.window_listeners,
        };
        map.get_mut(name)
    }

    /// Record an error for the embedder to collect via
    /// [`ScriptDocument::take_js_errors`](crate::ScriptDocument::take_js_errors).
    /// Errors beyond [`MAX_STORED_ERRORS`] are dropped (with a marker) until the
    /// stored errors are drained.
    pub fn record_error(&mut self, message: String) {
        use std::cmp::Ordering;
        self.console.push("error", &message);
        match self.uncaught_errors.len().cmp(&MAX_STORED_ERRORS) {
            Ordering::Less => self.uncaught_errors.push(message),
            Ordering::Equal => self
                .uncaught_errors
                .push("(further errors suppressed)".to_string()),
            Ordering::Greater => {}
        }
    }

    pub fn protos(&self) -> &DomProtos {
        self.protos
            .as_ref()
            .expect("DOM prototypes not initialised")
    }
}

/// Cloneable handle to the document and the runtime state. This is stored as
/// host-defined data on the Boa [`Context`](boa_engine::Context) so that native
/// functions can access the DOM.
#[derive(Clone, Trace, Finalize, JsData)]
pub(crate) struct DomCtx {
    #[unsafe_ignore_trace]
    pub doc: Rc<RefCell<BaseDocument>>,
    #[unsafe_ignore_trace]
    pub state: Rc<RefCell<RuntimeState>>,
}

impl DomCtx {
    pub fn new(doc: Rc<RefCell<BaseDocument>>) -> Self {
        // Start the script clock at the document's frame time, so that timers and `Date`
        // run on the same timeline as the document's animations
        let state = RuntimeState {
            clock: ScriptClock::new(doc.borrow().frame_time()),
            ..Default::default()
        };
        Self {
            doc,
            state: Rc::new(RefCell::new(state)),
        }
    }
}
