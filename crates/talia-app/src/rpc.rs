use crate::route::Route;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Who is on the other end of the socket.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientSession {
    pub session_id: String,
    /// One browser tab or window. Several share a session.
    pub client_id: String,
    pub scopes: BTreeSet<String>,
    /// The query of the `/ws` upgrade: surface, client version, capabilities.
    pub query: BTreeMap<String, String>,
}

/// Where [`ClientSession::set_route`] keeps the route, among the query's words.
const ROUTE: &str = "talia:route";
/// The same for [`ClientSession::set_of_account`].
const OF_ACCOUNT: &str = "talia:account";
/// The same for [`ClientSession::set_via_home`].
const VIA_HOME: &str = "talia:home";
/// The same for [`ClientSession::set_lets_nobody_in`].
const LETS_NOBODY_IN: &str = "talia:lets-nobody-in";

impl ClientSession {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.contains(scope)
    }

    /// How this connection reaches the server. Whoever makes the session says;
    /// what the client put in the query under the same name is dropped.
    pub fn set_route(&mut self, route: Route) {
        match route {
            Route::Relayed => self.query.remove(ROUTE),
            Route::Direct => self.query.insert(ROUTE.to_owned(), "direct".to_owned()),
            Route::TailscalePeer => self.query.insert(ROUTE.to_owned(), "tailscale".to_owned()),
        };
    }

    #[must_use]
    pub fn route(&self) -> Route {
        match self.query.get(ROUTE).map(String::as_str) {
            Some("direct") => Route::Direct,
            Some("tailscale") => Route::TailscalePeer,
            _ => Route::Relayed,
        }
    }

    /// Whether it is the session of a device that Talia Connect vouched for, bound to its key. As
    /// with the route, what the client says of it does not count.
    pub fn set_of_account(&mut self, is_so: bool) {
        self.query.remove(OF_ACCOUNT);
        if is_so {
            self.query.insert(OF_ACCOUNT.to_owned(), "yes".to_owned());
        }
    }

    #[must_use]
    pub fn is_of_account(&self) -> bool {
        self.query.contains_key(OF_ACCOUNT)
    }

    /// Whether it came to the port that is open at home for the devices of the account
    /// ([`crate::ViaHome`]). Nothing encrypts what goes over it, so it is told nothing that would be
    /// good for whoever reads it.
    pub fn set_via_home(&mut self, is_so: bool) {
        self.query.remove(VIA_HOME);
        if is_so {
            self.query.insert(VIA_HOME.to_owned(), "yes".to_owned());
        }
    }

    #[must_use]
    pub fn is_via_home(&self) -> bool {
        self.query.contains_key(VIA_HOME)
    }

    /// Whether it goes on without the account service, and so may open no way in that would last
    /// longer than it.
    pub fn set_lets_nobody_in(&mut self, is_so: bool) {
        self.query.remove(LETS_NOBODY_IN);
        if is_so {
            self.query
                .insert(LETS_NOBODY_IN.to_owned(), "yes".to_owned());
        }
    }

    #[must_use]
    pub fn lets_nobody_in(&self) -> bool {
        self.query.contains_key(LETS_NOBODY_IN)
    }
}

/// One call. Scopes were checked before the handler runs.
#[derive(Clone, Debug)]
pub struct RpcRequest {
    pub method: String,
    pub payload: Value,
    pub session: Arc<ClientSession>,
    /// Cancelled when the client interrupts the call or leaves.
    pub cancelled: CancellationToken,
}

impl RpcRequest {
    /// A call without a real client, for tests.
    pub fn local(method: &str, payload: Value) -> Self {
        Self {
            method: method.to_owned(),
            payload,
            session: Arc::new(ClientSession::default()),
            cancelled: CancellationToken::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum RpcError {
    /// An error of the method's own error schema, already encoded (`_tag` first).
    #[error("{0}")]
    Fail(Value),
    /// A defect: the client shows a generic failure and does not retry.
    #[error("{0}")]
    Die(String),
    #[error("interrupted")]
    Interrupted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the client closed the stream")]
pub struct SinkClosed;

impl From<SinkClosed> for RpcError {
    fn from(_: SinkClosed) -> Self {
        Self::Interrupted
    }
}

/// Where a stream handler puts its items. `send` waits while the client has not
/// acknowledged earlier chunks, so a handler never buffers for a slow client.
#[async_trait]
pub trait RpcSink: Send {
    /// One chunk. All items of the first chunk reach the client together, which
    /// upstream uses to put `synchronized` beside the snapshot.
    async fn send(&mut self, items: Vec<Value>) -> Result<(), SinkClosed>;
}

#[async_trait]
impl RpcSink for Vec<Value> {
    async fn send(&mut self, mut items: Vec<Value>) -> Result<(), SinkClosed> {
        self.append(&mut items);
        Ok(())
    }
}

#[async_trait]
pub trait Unary: Send + Sync {
    async fn call(&self, request: RpcRequest) -> Result<Value, RpcError>;
}

#[async_trait]
impl<F, Fut> Unary for F
where
    F: Fn(RpcRequest) -> Fut + Send + Sync,
    Fut: Future<Output = Result<Value, RpcError>> + Send,
{
    async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        self(request).await
    }
}

/// Returning ends the stream. A subscription waits for `request.cancelled`.
#[async_trait]
pub trait Streaming: Send + Sync {
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodKind {
    Unary,
    Stream,
}

/// A harmless answer for a method nobody has built yet.
#[derive(Clone, Debug, PartialEq)]
pub enum Placeholder {
    /// A unary method answers with this value.
    Value(Value),
    /// A stream sends these items, then stays open and silent.
    ThenOpen(Vec<Value>),
    /// The same with items made from the payload.
    ThenOpenWith(Items),
    /// A unary method answers with what this makes of the payload, which may
    /// be a refusal.
    AnswerWith(Answer),
}

type AnswerFn = dyn Fn(&Value) -> Result<Value, RpcError> + Send + Sync;

/// The answer of a unary method, made when it is asked.
#[derive(Clone)]
pub struct Answer(Arc<AnswerFn>);

impl Answer {
    pub fn new(answer: impl Fn(&Value) -> Result<Value, RpcError> + Send + Sync + 'static) -> Self {
        Self(Arc::new(answer))
    }
}

impl std::fmt::Debug for Answer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Answer")
    }
}

impl PartialEq for Answer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

type ItemsFn = dyn Fn(&Value) -> Vec<Value> + Send + Sync;

/// The first items of a stream, made from its payload.
#[derive(Clone)]
pub struct Items(Arc<ItemsFn>);

impl Items {
    pub fn new(items: impl Fn(&Value) -> Vec<Value> + Send + Sync + 'static) -> Self {
        Self(Arc::new(items))
    }
}

impl std::fmt::Debug for Items {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Items")
    }
}

impl PartialEq for Items {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Every method a client can call and what answers it.
///
/// A handler beats a placeholder. A known method with neither gets a defect
/// (unary) or an open, silent stream. An unknown tag dies with the sentence of
/// Effect's `RpcServer.ts:286`.
#[derive(Clone, Default)]
pub struct RpcTable {
    pub(crate) unary: BTreeMap<String, Arc<dyn Unary>>,
    pub(crate) streams: BTreeMap<String, Arc<dyn Streaming>>,
    pub(crate) placeholders: BTreeMap<String, Placeholder>,
    /// All methods of the contract, from `talia-contracts`.
    pub(crate) known: BTreeMap<String, MethodKind>,
}

impl RpcTable {
    pub fn is_built(&self, method: &str) -> bool {
        self.unary.contains_key(method) || self.streams.contains_key(method)
    }

    pub fn kind(&self, method: &str) -> Option<MethodKind> {
        if self.streams.contains_key(method) {
            return Some(MethodKind::Stream);
        }
        if self.unary.contains_key(method) {
            return Some(MethodKind::Unary);
        }
        match self.placeholders.get(method) {
            Some(Placeholder::ThenOpen(_) | Placeholder::ThenOpenWith(_)) => {
                Some(MethodKind::Stream)
            }
            Some(Placeholder::Value(_) | Placeholder::AnswerWith(_)) => Some(MethodKind::Unary),
            None => self.known.get(method).copied(),
        }
    }

    pub fn has_placeholder(&self, method: &str) -> bool {
        self.placeholders.contains_key(method)
    }

    /// Everything that gets an answer other than "unknown", by name.
    pub fn methods(&self) -> BTreeMap<String, MethodKind> {
        self.known
            .keys()
            .chain(self.unary.keys())
            .chain(self.streams.keys())
            .chain(self.placeholders.keys())
            .filter_map(|method| Some((method.clone(), self.kind(method)?)))
            .collect()
    }

    /// Methods registered as one kind that the contract has as the other, or
    /// does not have: a typing mistake no client could reach.
    pub fn misfits(&self) -> Vec<String> {
        self.methods()
            .into_iter()
            .filter(|(method, kind)| self.known.get(method) != Some(kind))
            .map(|(method, _)| method)
            .collect()
    }

    /// Known methods without a handler, for the parity list.
    pub fn unbuilt(&self) -> impl Iterator<Item = &str> {
        self.known
            .keys()
            .map(String::as_str)
            .filter(|method| !self.is_built(method))
    }

    fn unknown(method: &str) -> RpcError {
        RpcError::Die(format!("Unknown request tag: {method}"))
    }

    pub async fn call(&self, request: RpcRequest) -> Result<Value, RpcError> {
        if let Some(handler) = self.unary.get(&request.method) {
            return handler.call(request).await;
        }
        match self.placeholders.get(&request.method) {
            Some(Placeholder::Value(value)) => Ok(value.clone()),
            Some(Placeholder::AnswerWith(answer)) => (answer.0)(&request.payload),
            _ if self.known.contains_key(&request.method) => Err(RpcError::Die(format!(
                "{} is not available on this server yet",
                request.method
            ))),
            _ => Err(Self::unknown(&request.method)),
        }
    }

    /// An unbuilt stream stays open and silent: a defect would make the client
    /// park or retry the subscription and log it.
    pub async fn stream(
        &self,
        request: RpcRequest,
        sink: &mut dyn RpcSink,
    ) -> Result<(), RpcError> {
        if let Some(handler) = self.streams.get(&request.method) {
            return handler.run(request, sink).await;
        }
        let items = match self.placeholders.get(&request.method) {
            Some(Placeholder::ThenOpen(items)) => items.clone(),
            Some(Placeholder::ThenOpenWith(items)) => (items.0)(&request.payload),
            _ if self.known.contains_key(&request.method) => Vec::new(),
            _ => return Err(Self::unknown(&request.method)),
        };
        if !items.is_empty() {
            sink.send(items).await?;
        }
        request.cancelled.cancelled().await;
        Err(RpcError::Interrupted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn misfits_are_methods_the_contract_does_not_have_that_way() {
        let mut table = RpcTable::default();
        for (name, kind) in [
            ("a", MethodKind::Unary),
            ("b", MethodKind::Stream),
            ("c", MethodKind::Stream),
        ] {
            table.known.insert(name.to_owned(), kind);
        }
        let empty = || Placeholder::Value(Value::Null);
        table.placeholders.insert("a".to_owned(), empty());
        table.placeholders.insert("b".to_owned(), empty());
        table.placeholders.insert("typo".to_owned(), empty());
        assert_eq!(table.misfits(), ["b", "typo"]);
        assert_eq!(table.methods().len(), 4);
    }
}
