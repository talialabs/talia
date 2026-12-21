//! Handlers by method name, and what they are handed.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::sync::Arc;

use futures_util::future::{BoxFuture, FutureExt};
use futures_util::stream::{BoxStream, Stream, StreamExt};
use serde_json::{Value, json};

use crate::connection::Sink;
use crate::envelope::RequestId;

/// Why a request failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    /// A typed error of the method, already encoded as the method's error
    /// schema encodes it, e.g. `{"_tag":"EnvironmentAuthorizationError",…}`.
    Fail(Value),
    /// A defect: something no error schema covers. A panicking handler ends as
    /// one. It fails only its own request.
    Die(Value),
    /// The server stopped the request: the client sees it as interrupted.
    Interrupt,
}

impl Failure {
    /// The defect upstream sends for a thrown `Error` with this message.
    pub fn error(message: impl Into<String>) -> Self {
        Self::Die(json!({ "name": "Error", "message": message.into() }))
    }
}

/// The values of one `Chunk` message of a stream. An empty chunk sends nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chunk(pub Vec<Value>);

impl From<Value> for Chunk {
    fn from(value: Value) -> Self {
        Self(vec![value])
    }
}

impl From<Vec<Value>> for Chunk {
    fn from(values: Vec<Value>) -> Self {
        Self(values)
    }
}

/// What the layer that accepted a connection knows about it: the session, its
/// scopes, anything else handlers need. Values are kept by type.
#[derive(Default)]
pub struct ConnectionContext {
    values: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
    headers: Vec<(String, String)>,
}

impl ConnectionContext {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Keeps `value`, replacing one of the same type.
    pub fn insert<T: Any + Send + Sync>(&mut self, value: T) {
        self.values.insert(TypeId::of::<T>(), Box::new(value));
    }

    /// [`Self::insert`] for building a context in one expression.
    #[must_use]
    pub fn with<T: Any + Send + Sync>(mut self, value: T) -> Self {
        self.insert(value);
        self
    }

    #[must_use]
    pub fn get<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.values.get(&TypeId::of::<T>())?.downcast_ref()
    }

    /// The headers of the upgrade request, with lowercase names.
    #[must_use]
    pub fn headers(&self) -> &[(String, String)] {
        &self.headers
    }

    /// Sets them. [`crate::RpcSocket::serve`] does this itself.
    pub fn set_headers(&mut self, headers: Vec<(String, String)>) {
        self.headers = headers;
    }
}

impl fmt::Debug for ConnectionContext {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // What is kept may hold credentials.
        formatter
            .debug_struct("ConnectionContext")
            .finish_non_exhaustive()
    }
}

/// The trace a client put on a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trace {
    pub trace_id: String,
    pub span_id: String,
    pub sampled: Option<bool>,
}

/// One request, as its handler sees it.
#[derive(Debug, Clone)]
pub struct RequestContext {
    pub(crate) connection: Arc<ConnectionContext>,
    pub(crate) method: Arc<str>,
    pub(crate) id: RequestId,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) trace: Option<Trace>,
}

impl RequestContext {
    #[must_use]
    pub fn connection(&self) -> &Arc<ConnectionContext> {
        &self.connection
    }

    /// Shorthand for a value of the connection's context.
    #[must_use]
    pub fn get<T: Any + Send + Sync>(&self) -> Option<&T> {
        self.connection.get()
    }

    #[must_use]
    pub fn method(&self) -> &str {
        &self.method
    }

    #[must_use]
    pub fn id(&self) -> &RequestId {
        &self.id
    }

    #[must_use]
    pub fn trace(&self) -> Option<&Trace> {
        self.trace.as_ref()
    }

    /// A header of this request. As upstream does, the upgrade's headers come
    /// first and repeated names are joined with `", "`.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<String> {
        let values: Vec<&str> = self
            .connection
            .headers
            .iter()
            .chain(&self.headers)
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect();
        (!values.is_empty()).then(|| values.join(", "))
    }
}

type UnaryFuture = BoxFuture<'static, Result<Value, Failure>>;
type StreamFuture = BoxFuture<'static, Result<BoxStream<'static, Result<Chunk, Failure>>, Failure>>;
type PushFuture = BoxFuture<'static, Result<(), Failure>>;
type Guard = dyn Fn(&RequestContext, &Value) -> Result<(), Failure> + Send + Sync;

pub(crate) enum Handler {
    Unary(Box<dyn Fn(Value, RequestContext) -> UnaryFuture + Send + Sync>),
    Stream(Box<dyn Fn(Value, RequestContext) -> StreamFuture + Send + Sync>),
    Push(Box<dyn Fn(Value, RequestContext, Sink) -> PushFuture + Send + Sync>),
}

/// The methods of a server. Every crate that serves some adds them here.
///
/// A handler gets the request's payload as the client sent it, so it decodes
/// it itself; a payload it cannot read is a [`Failure::Die`] with a message,
/// as upstream answers one.
///
/// A handler runs on the connection's task until it first waits, so that
/// requests start in the order they were sent. Do not block in it. It is
/// dropped where it is when the client interrupts the request or goes away;
/// work that must finish belongs in a task of its own.
#[derive(Default)]
pub struct Router {
    methods: HashMap<Box<str>, Arc<Handler>>,
    guard: Option<Box<Guard>>,
}

impl Router {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a method that answers once.
    ///
    /// # Panics
    ///
    /// When `method` already has a handler.
    pub fn unary<F, Fut>(&mut self, method: impl Into<String>, handler: F)
    where
        F: Fn(Value, RequestContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Value, Failure>> + Send + 'static,
    {
        let handler = Handler::Unary(Box::new(move |payload, request| {
            handler(payload, request).boxed()
        }));
        self.add(method.into(), handler);
    }

    /// Registers a method that answers with a stream. The stream is polled
    /// again only when the client has room for its next chunk, so a source
    /// that does not wait to be polled has to buffer.
    ///
    /// Items are single values or `Vec`s of them; the values of one item are
    /// sent in one message.
    ///
    /// # Panics
    ///
    /// When `method` already has a handler.
    pub fn stream<F, Fut, S, C>(&mut self, method: impl Into<String>, handler: F)
    where
        F: Fn(Value, RequestContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<S, Failure>> + Send + 'static,
        S: Stream<Item = Result<C, Failure>> + Send + 'static,
        C: Into<Chunk> + 'static,
    {
        let handler = Handler::Stream(Box::new(move |payload, request| {
            let started = handler(payload, request);
            async move {
                let stream = started.await?;
                Ok(stream.map(|item| item.map(Into::into)).boxed())
            }
            .boxed()
        }));
        self.add(method.into(), handler);
    }

    /// Registers a method that sends its stream's chunks itself, through a
    /// [`Sink`]. The stream ends when the handler returns.
    ///
    /// # Panics
    ///
    /// When `method` already has a handler.
    pub fn push<F, Fut>(&mut self, method: impl Into<String>, handler: F)
    where
        F: Fn(Value, RequestContext, Sink) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), Failure>> + Send + 'static,
    {
        let handler = Handler::Push(Box::new(move |payload, request, sink| {
            handler(payload, request, sink).boxed()
        }));
        self.add(method.into(), handler);
    }

    /// A check run before every handler, for authorization. Its failure is the
    /// request's failure.
    pub fn guard<F>(&mut self, guard: F)
    where
        F: Fn(&RequestContext, &Value) -> Result<(), Failure> + Send + Sync + 'static,
    {
        self.guard = Some(Box::new(guard));
    }

    /// The names of the registered methods.
    pub fn methods(&self) -> impl Iterator<Item = &str> {
        self.methods.keys().map(AsRef::as_ref)
    }

    fn add(&mut self, method: String, handler: Handler) {
        let previous = self
            .methods
            .insert(method.clone().into(), Arc::new(handler));
        assert!(previous.is_none(), "two handlers for {method}");
    }

    pub(crate) fn handler(&self, method: &str) -> Option<Arc<Handler>> {
        self.methods.get(method).cloned()
    }

    pub(crate) fn check(&self, request: &RequestContext, payload: &Value) -> Result<(), Failure> {
        match &self.guard {
            Some(guard) => guard(request, payload),
            None => Ok(()),
        }
    }
}

impl fmt::Debug for Router {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Router")
            .field("methods", &self.methods.len())
            .finish_non_exhaustive()
    }
}
