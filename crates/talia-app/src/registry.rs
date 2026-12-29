use std::any::{Any, TypeId, type_name};
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, OnceLock};

use axum::http::Method;
use axum::routing::MethodRouter;
use tokio_util::sync::CancellationToken;

use crate::lifecycle::{HookError, HookFuture, Phase, StartHook, StopHook};
use crate::rpc::{ClientSession, MethodKind, Placeholder, RpcTable, Streaming, Unary};

/// One feature crate's entry point.
pub trait Feature: Send + Sync {
    fn name(&self) -> &'static str;
    /// Runs once, before anything starts. Only records what the feature offers
    /// and needs: no I/O, no spawning. That goes into a start hook.
    fn register(&self, app: &mut Registry);
}

/// A service another feature provides. `get` works from the first start hook on.
pub struct Need<T: ?Sized>(Arc<OnceLock<Arc<T>>>);

impl<T: ?Sized> Clone for Need<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: ?Sized> Need<T> {
    /// An already resolved handle, for tests that build a service directly.
    pub fn ready(service: Arc<T>) -> Self {
        let cell = OnceLock::new();
        let _ = cell.set(service);
        Self(Arc::new(cell))
    }

    /// # Panics
    ///
    /// If called inside `Feature::register`, before every feature registered.
    pub fn get(&self) -> &Arc<T> {
        self.0
            .get()
            .expect("a service is only available after all features have registered")
    }
}

/// Like [`Need`], for a service the server can run without. This is how a crate
/// calls into a feature that is not built yet.
pub struct Want<T: ?Sized>(Arc<OnceLock<Arc<T>>>);

impl<T: ?Sized> Clone for Want<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: ?Sized> Want<T> {
    pub fn ready(service: Arc<T>) -> Self {
        Self(Need::ready(service).0)
    }

    pub fn absent() -> Self {
        Self(Arc::new(OnceLock::new()))
    }

    pub fn get(&self) -> Option<&Arc<T>> {
        self.0.get()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Problem {
    #[error("{feature} needs {service}, which no feature provides")]
    Missing {
        feature: &'static str,
        service: &'static str,
    },
    #[error("{what} is registered by both {first} and {second}")]
    Duplicate {
        what: String,
        first: &'static str,
        second: &'static str,
    },
}

/// Everything wrong with a set of features, reported at once.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub struct Problems(pub Vec<Problem>);

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lines: Vec<String> = self.0.iter().map(ToString::to_string).collect();
        f.write_str(&lines.join("; "))
    }
}

pub struct HttpRoute {
    pub feature: &'static str,
    pub method: Method,
    /// An axum path pattern.
    pub path: String,
    pub handler: MethodRouter,
}

pub type SocketClosedHook = Arc<dyn Fn(&ClientSession) + Send + Sync>;

type Services = HashMap<TypeId, Box<dyn Any + Send + Sync>>;

struct Request {
    feature: &'static str,
    service: &'static str,
    required: bool,
    /// False when the service is missing.
    fill: Box<dyn FnOnce(&Services) -> bool + Send>,
}

trait Slot: Send {
    fn any(&mut self) -> &mut dyn Any;
    fn finish(self: Box<Self>) -> Box<dyn Any + Send + Sync>;
}

struct SlotOf<T>(T);

impl<T: Send + Sync + 'static> Slot for SlotOf<T> {
    fn any(&mut self) -> &mut dyn Any {
        &mut self.0
    }
    fn finish(self: Box<Self>) -> Box<dyn Any + Send + Sync> {
        Box::new(Arc::new(self.0))
    }
}

/// What features have offered so far. Mistakes are collected, not returned, so
/// `register` stays a plain list; [`Registry::finish`] reports all of them.
#[derive(Default)]
pub struct Registry {
    feature: &'static str,
    owners: HashMap<String, &'static str>,
    services: Services,
    requests: Vec<Request>,
    slots: HashMap<TypeId, Box<dyn Slot>>,
    rpc: RpcTable,
    http: Vec<HttpRoute>,
    fallback: Option<MethodRouter>,
    start: Vec<(Phase, &'static str, StartHook)>,
    stop: Vec<(&'static str, StopHook)>,
    socket_closed: Vec<SocketClosedHook>,
    problems: Vec<Problem>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, feature: &dyn Feature) -> &mut Self {
        self.feature = feature.name();
        feature.register(self);
        self
    }

    fn claim(&mut self, what: String) -> bool {
        let second = self.feature;
        if let Some(first) = self.owners.get(&what) {
            self.problems.push(Problem::Duplicate {
                what,
                first,
                second,
            });
            return false;
        }
        self.owners.insert(what, second);
        true
    }

    /// Offers a service, usually as a trait object: `provides::<dyn Reads>(..)`.
    pub fn provides<T: ?Sized + Send + Sync + 'static>(&mut self, service: Arc<T>) {
        if self.claim(format!("service {}", type_name::<T>())) {
            self.services.insert(TypeId::of::<T>(), Box::new(service));
        }
    }

    /// Asks for a service. The server does not start if nobody provides it.
    pub fn needs<T: ?Sized + Send + Sync + 'static>(&mut self) -> Need<T> {
        Need(self.request::<T>(true))
    }

    /// Asks for a service that may be missing.
    pub fn wants<T: ?Sized + Send + Sync + 'static>(&mut self) -> Want<T> {
        Want(self.request::<T>(false))
    }

    fn request<T: ?Sized + Send + Sync + 'static>(
        &mut self,
        required: bool,
    ) -> Arc<OnceLock<Arc<T>>> {
        let cell = Arc::new(OnceLock::new());
        let target = Arc::clone(&cell);
        self.requests.push(Request {
            feature: self.feature,
            service: type_name::<T>(),
            required,
            fill: Box::new(move |services| {
                let found = services
                    .get(&TypeId::of::<T>())
                    .and_then(|service| service.downcast_ref::<Arc<T>>());
                match found {
                    Some(service) => target.set(Arc::clone(service)).is_ok(),
                    None => false,
                }
            }),
        });
        cell
    }

    /// A list many features add to and one feature reads: command handlers, MCP
    /// tools, environment capabilities. After registration the filled value is a
    /// service of type `T`. The reader calls `slot` too, so an empty list exists.
    pub fn slot<T: Default + Send + Sync + 'static>(&mut self) -> &mut T {
        self.slots
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(SlotOf(T::default())))
            .any()
            .downcast_mut::<T>()
            .expect("slots are keyed by their type")
    }

    /// Reports two features that fill the same place of a slot.
    pub fn claim_in_slot(&mut self, what: String) -> bool {
        self.claim(what)
    }

    pub fn unary(&mut self, method: &str, handler: impl Unary + 'static) {
        if self.claim(format!("method {method}")) {
            self.rpc.unary.insert(method.to_owned(), Arc::new(handler));
        }
    }

    pub fn stream(&mut self, method: &str, handler: impl Streaming + 'static) {
        if self.claim(format!("method {method}")) {
            self.rpc
                .streams
                .insert(method.to_owned(), Arc::new(handler));
        }
    }

    /// An answer until someone builds the method. Registering the method
    /// elsewhere replaces it without a change here.
    pub fn placeholder(&mut self, method: &str, answer: Placeholder) {
        self.rpc.placeholders.insert(method.to_owned(), answer);
    }

    /// The contract's method list. Only the RPC transport's feature calls this.
    pub fn known_methods(&mut self, methods: impl IntoIterator<Item = (String, MethodKind)>) {
        self.rpc.known.extend(methods);
    }

    pub fn http(&mut self, method: Method, path: &str, handler: MethodRouter) {
        if self.claim(format!("route {method} {path}")) {
            self.http.push(HttpRoute {
                feature: self.feature,
                method,
                path: path.to_owned(),
                handler,
            });
        }
    }

    /// Requests no route matches: the web app's files.
    pub fn http_fallback(&mut self, handler: MethodRouter) {
        if self.claim("the HTTP fallback".to_owned()) {
            self.fallback = Some(handler);
        }
    }

    pub fn on_start<F, Fut>(&mut self, phase: Phase, hook: F)
    where
        F: Fn(CancellationToken) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), HookError>> + Send + 'static,
    {
        self.start.push((
            phase,
            self.feature,
            Arc::new(move |stop| Box::pin(hook(stop)) as HookFuture),
        ));
    }

    /// Runs after a client's socket closed, however it ended.
    pub fn on_socket_closed(&mut self, hook: impl Fn(&ClientSession) + Send + Sync + 'static) {
        self.socket_closed.push(Arc::new(hook));
    }

    /// Runs at shutdown, before the start hooks' token is cancelled. What it
    /// waits for and how long it may take is in `talia-server`'s `stopping.rs`.
    /// One that takes longer goes on, but the store is closed meanwhile.
    pub fn on_stop<F, Fut>(&mut self, hook: F)
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), HookError>> + Send + 'static,
    {
        self.stop.push((
            self.feature,
            Arc::new(move || Box::pin(hook()) as HookFuture),
        ));
    }

    /// The calls of the features added, without connecting any service: enough
    /// to list them.
    #[must_use]
    pub fn into_calls(self) -> RpcTable {
        self.rpc
    }

    /// Connects every need to its service.
    pub fn finish(mut self) -> Result<App, Problems> {
        for (id, slot) in self.slots {
            self.services.insert(id, slot.finish());
        }
        for request in self.requests {
            if !(request.fill)(&self.services) && request.required {
                self.problems.push(Problem::Missing {
                    feature: request.feature,
                    service: request.service,
                });
            }
        }
        if !self.problems.is_empty() {
            return Err(Problems(self.problems));
        }
        // Stable: features of one phase keep their order.
        self.start.sort_by_key(|(phase, ..)| *phase);
        self.stop.reverse();
        Ok(App {
            rpc: self.rpc,
            http: self.http,
            fallback: self.fallback,
            start: self.start,
            stop: self.stop,
            socket_closed: self.socket_closed,
        })
    }
}

/// The assembled server, before anything runs.
pub struct App {
    pub rpc: RpcTable,
    pub http: Vec<HttpRoute>,
    pub fallback: Option<MethodRouter>,
    pub start: Vec<(Phase, &'static str, StartHook)>,
    pub stop: Vec<(&'static str, StopHook)>,
    /// Told after a client's socket closed.
    pub socket_closed: Vec<SocketClosedHook>,
}

impl fmt::Debug for App {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("App")
            .field("routes", &self.http.len())
            .field("start", &self.start.len())
            .finish_non_exhaustive()
    }
}

pub fn assemble(features: &[&dyn Feature]) -> Result<App, Problems> {
    let mut registry = Registry::new();
    for feature in features {
        registry.add(*feature);
    }
    registry.finish()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::rpc::{Items, RpcError, RpcRequest};

    struct Named(&'static str, fn(&mut Registry));
    impl Feature for Named {
        fn name(&self) -> &'static str {
            self.0
        }
        fn register(&self, app: &mut Registry) {
            (self.1)(app);
        }
    }

    #[test]
    fn reports_missing_services_and_duplicates_together() {
        let a = Named("a", |app| {
            app.needs::<String>();
            app.wants::<u32>();
            app.unary("x", |_| async { Ok(Value::Null) });
        });
        let b = Named("b", |app| app.unary("x", |_| async { Ok(Value::Null) }));
        let Err(Problems(problems)) = assemble(&[&a, &b]) else {
            panic!("should not fit");
        };
        assert_eq!(problems.len(), 2);
        assert_eq!(
            problems[0].to_string(),
            "method x is registered by both a and b"
        );
        assert!(problems[1].to_string().starts_with("a needs "));
    }

    #[tokio::test]
    async fn a_handler_beats_a_placeholder_and_slots_become_services() {
        let reader = Named("reader", |app| {
            app.slot::<Vec<&'static str>>();
            let list = app.needs::<Vec<&'static str>>();
            app.unary("list", move |_| {
                let list = list.clone();
                async move { Ok(json!(**list.get())) }
            });
            app.placeholder("list", Placeholder::Value(json!("placeholder")));
            app.placeholder("later", Placeholder::Value(json!([])));
            app.known_methods([("never".to_owned(), MethodKind::Unary)]);
        });
        let writer = Named("writer", |app| app.slot::<Vec<&'static str>>().push("one"));
        let app = assemble(&[&reader, &writer]).expect("fits");
        let call = |method| app.rpc.call(RpcRequest::local(method, Value::Null));
        assert_eq!(call("list").await, Ok(json!(["one"])));
        assert_eq!(call("later").await, Ok(json!([])));
        assert_eq!(
            call("never").await,
            Err(RpcError::Die(
                "never is not available on this server yet".into()
            ))
        );
        assert_eq!(
            call("nope").await,
            Err(RpcError::Die("Unknown request tag: nope".into()))
        );
        assert_eq!(app.rpc.unbuilt().collect::<Vec<_>>(), ["never"]);
    }

    #[tokio::test]
    async fn an_unbuilt_stream_stays_open_until_the_client_leaves() {
        let feature = Named("f", |app| {
            app.placeholder("s", Placeholder::ThenOpen(vec![json!(1)]));
        });
        let app = assemble(&[&feature]).expect("fits");
        let request = RpcRequest::local("s", Value::Null);
        request.cancelled.cancel();
        let mut items = Vec::new();
        let end = app.rpc.stream(request, &mut items).await;
        assert_eq!(items, [json!(1)]);
        assert_eq!(end, Err(RpcError::Interrupted));
    }

    #[tokio::test]
    async fn an_unbuilt_stream_can_depend_on_what_was_asked() {
        let feature = Named("f", |app| {
            let items = Items::new(|payload| match &payload["id"] {
                Value::String(id) => vec![json!(id)],
                _ => Vec::new(),
            });
            app.placeholder("s", Placeholder::ThenOpenWith(items));
        });
        let app = assemble(&[&feature]).expect("fits");
        assert_eq!(app.rpc.kind("s"), Some(MethodKind::Stream));
        for (id, expected) in [("b", vec![json!("b")]), ("c", vec![json!("c")])] {
            let request = RpcRequest::local("s", json!({ "id": id }));
            request.cancelled.cancel();
            let mut items = Vec::new();
            let end = app.rpc.stream(request, &mut items).await;
            assert_eq!(items, expected);
            assert_eq!(end, Err(RpcError::Interrupted));
        }
    }
}
